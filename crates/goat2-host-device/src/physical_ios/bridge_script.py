"""Physical iOS bridge protocol primitives and loopback server."""
import asyncio
from collections import deque
import contextlib
import errno
import inspect
import math
import re
import struct

DISPLAYSERVICE_NAL_TRAILER = bytes.fromhex("04f00ac0000003000004ec0ab003")
DISPLAYSERVICE_RTP_CLOCK_HZ = 24_000
MAX_RTP_REORDER_PACKETS = 128
DEFAULT_RTP_REORDER_DELAY_SECS = 0.035
KEYFRAME_CACHE_TTL_SECS = 5.0
KEYFRAME_CACHE_MAX_ENTRIES = 8
KEYFRAME_CACHE_MAX_BYTES = 16 * 1024 * 1024
MAX_AU_BYTES = 8 * 1024 * 1024
DEFAULT_BLOCKED_BUNDLE_PREFIXES = (
    "com.apple.passbook", "com.apple.wallet", "com.apple.passwords", "com.chase",
    "com.citi", "com.capitalone", "com.squareup.cash", "com.robinhood",
    "com.revolut", "com.wise", "com.kakaopay", "com.kakaobank",
    "com.vivarepublica.cash", "com.viva.republica.toss", "viva.republica.toss",
    "com.shinhan", "com.kbstar", "com.kbcard", "com.wooribank", "com.hanabank",
    "com.nhbank", "com.okta",
    "com.duosecurity", "com.1password", "com.bitwarden", "io.metamask",
    "com.ledger", "com.bankofamerica", "com.wellsfargo", "com.paypal",
    "com.venmo", "com.coinbase", "com.binance", "com.google.authenticator",
    "com.microsoft.azureauthenticator", "com.agilebits.onepassword",
)
_BUNDLE = re.compile(r"[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\Z", re.ASCII)
_UDID = re.compile(r"[0-9A-Fa-f-]{1,64}\Z", re.ASCII)


def validate_udid(value):
    if not isinstance(value, str) or not _UDID.fullmatch(value):
        raise ValueError("invalid UDID")
    return value.upper()


def is_bundle_blocked(bundle_id, extra_blocked=()):
    if not isinstance(bundle_id, str) or not _BUNDLE.fullmatch(bundle_id):
        return True
    bundle_id = bundle_id.lower()
    for prefix in (*DEFAULT_BLOCKED_BUNDLE_PREFIXES, *extra_blocked):
        if not isinstance(prefix, str) or not _BUNDLE.fullmatch(prefix):
            return True
        prefix = prefix.lower()
        if bundle_id == prefix or bundle_id.startswith(prefix + "."):
            return True
    return False


def is_blocked_for_agents(bundle_id, block_sensitive, protected_apps=None):
    """Whether an agent has to stay out of an app: always for one the person added, and for the
    built-in ones while blocking is on unless the person allowed it. `protected_apps` is the
    host's `{added, excluded}`; the host validated it."""
    lists = protected_apps if isinstance(protected_apps, dict) else {}
    low = bundle_id.strip().lower() if isinstance(bundle_id, str) else ""
    if low in (lists.get("added") or ()):
        return True
    return bool(block_sensitive) and low not in (lists.get("excluded") or ()) and is_bundle_blocked(bundle_id)


def select_text_input_strategy(value):
    # Default to Pasteboard + Cmd+V even for ASCII so Korean/CJK/non-US IMEs
    # never mangle typed text; callers may explicitly request "ascii_hid".
    return "pasteboard_cmd_v"


def transform_hid_point(sx, sy, rotation):
    if not all(isinstance(v, (int, float)) and math.isfinite(v) and 0 <= v <= 1 for v in (sx, sy)):
        raise ValueError("invalid normalized point")
    rotations = {"rot0": (sx, sy), "rot90": (sy, 1 - sx),
                 "rot180": (1 - sx, 1 - sy), "rot270": (1 - sy, sx)}
    if rotation not in rotations:
        raise ValueError("invalid rotation")
    return rotations[rotation]


async def _maybe_await(value):
    return await value if inspect.isawaitable(value) else value


async def _maybe_aiter(value):
    """Materialize an async iterable, awaitable iterable, or sync iterable into a list."""
    value = await _maybe_await(value)
    if hasattr(value, "__aiter__"):
        return [item async for item in value]
    return list(value)


async def _close_if_present(obj):
    if obj is None:
        return
    close_fn = getattr(obj, "aclose", None) or getattr(obj, "close", None)
    if callable(close_fn):
        try:
            await _maybe_await(close_fn())
        except Exception:
            pass


class _ServiceSession:
    """Async context manager supporting both pymobiledevice3 v11 async services and sync mocks."""

    def __init__(self, svc):
        self._svc = svc
        self._entered_async = False
        self._entered_sync = False

    async def __aenter__(self):
        if hasattr(self._svc, "__aenter__"):
            self._entered_async = True
            return await self._svc.__aenter__()
        if hasattr(self._svc, "connect"):
            await _maybe_await(self._svc.connect())
            return self._svc
        if hasattr(self._svc, "__enter__"):
            self._entered_sync = True
            return self._svc.__enter__()
        return self._svc

    async def __aexit__(self, exc_type, exc_val, exc_tb):
        if self._entered_async:
            await self._svc.__aexit__(exc_type, exc_val, exc_tb)
        elif self._entered_sync:
            self._svc.__exit__(exc_type, exc_val, exc_tb)
        else:
            await _close_if_present(self._svc)


def _use_service(svc):
    return _ServiceSession(svc)


def _pairing_required():
    return BridgeError(409, "pairing_required",
                       "Connect by USB, unlock the device and approve trust during explicit pairing.")


def _raise_if_trust_error(exc):
    # Do not classify an unrelated transport failure by matching free-form error text.
    seen = set()
    while exc is not None and id(exc) not in seen:
        seen.add(id(exc))
        if any(cls.__name__ in {"NotTrustedError", "NotPairedError", "PairingError",
                                "FatalPairingError", "InvalidHostIDError", "UserDeniedPairingError",
                                "PairingDialogResponsePendingError", "PasswordRequiredError"}
               for cls in type(exc).__mro__):
            raise _pairing_required() from exc
        exc = exc.__cause__ or exc.__context__


async def _create_usbmux_lockdown(factory, serial, *, autopair=False):
    kwargs = {"serial": serial, "autopair": autopair}
    if autopair:
        # Only the owner pairing action may request trust. Stay within the host request timeout.
        kwargs.update(connection_type="USB", pair_timeout=20)
    try:
        signature = inspect.signature(factory)
        # A catch-all keyword parameter alone gives no assurance the flag is honored.
        if not kwargs.keys() <= signature.parameters.keys():
            raise TypeError("Missing explicit lockdown controls")
        signature.bind(**kwargs)
    except (TypeError, ValueError) as exc:
        raise BridgeError(503, "sidecar_unavailable", "Explicit pairing controls unavailable") from exc
    try:
        client = await _maybe_await(factory(**kwargs))
    except Exception as exc:
        _raise_if_trust_error(exc)
        raise
    paired = getattr(client, "paired", None)
    actual = getattr(client, "udid", None)
    if paired is False or (autopair and (
        paired is not True or not isinstance(actual, str) or actual.upper() != serial.upper()
    )):
        await _close_if_present(client)
        raise _pairing_required()
    return client


_VERIFY_REJECTED = (0x02, 0x04)  # authentication failed, unknown peer
_TLV_ERROR = 0x07
_PAIRING_HOOKS = ("_send_receive_pairing_data", "_save_pair_record_on_peer", "pair_record_path",
                  "save_pair_record", "connect")


def _tlv8_value(data, wanted):
    """The first value of one type in a TLV8 buffer, else None."""
    pos = 0
    while pos + 2 <= len(data):
        kind, size = data[pos], data[pos + 1]
        if kind == wanted:
            return bytes(data[pos + 2:pos + 2 + size])
        pos += 2 + size
    return None


def _observed_pairing_service(base):
    """The library's USB pairing service, with two additions: the record can live in a file the
    caller names, and the phone's answer to our own key is kept.

    The library reports every refusal the same way, a passing one ("try later") included. Only the
    answer to the second message says that the phone does not know our key.
    """
    if any(not hasattr(base, name) for name in _PAIRING_HOOKS):
        raise BridgeError(503, "sidecar_unavailable", "Explicit pairing controls unavailable")

    class ObservedPairingService(base):
        goat_record_path = None
        goat_key_answer = None

        @property
        def pair_record_path(self):
            return self.goat_record_path or super().pair_record_path

        async def _send_receive_pairing_data(self, pairing_data):
            reply = await super()._send_receive_pairing_data(pairing_data)
            if pairing_data.get("kind") == "verifyManualPairing" and pairing_data.get("startNewSession") is False:
                error = _tlv8_value(reply, _TLV_ERROR)
                self.goat_key_answer = None if not error else error[0]
            return reply

        async def _save_pair_record_on_peer(self):
            before = self.ed25519_private_key
            try:
                return await super()._save_pair_record_on_peer()
            finally:
                # The phone may know this key from here on, whatever happens to the connection.
                if self.ed25519_private_key is not before:
                    if not hasattr(self, "remote_unlock_host_key"):
                        self.remote_unlock_host_key = ""
                    self.save_pair_record()

        def save_pair_record(self):
            # Whole or not at all: the phone may accept this key already.
            target = self.pair_record_path
            partial = target.with_name(f"goat-partial-{target.name}")
            partial.unlink(missing_ok=True)
            os.close(os.open(partial, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
            self.goat_record_path = partial
            try:
                super().save_pair_record()
                os.replace(partial, target)
            finally:
                self.goat_record_path = target
                partial.unlink(missing_ok=True)

    return ObservedPairingService


def _usable_pair_record(path):
    """Whether a RemotePairing record can be tried. A file that is no record counts as none; one
    that can not be read at all is an error, so it is never replaced."""
    try:
        record = plistlib.loads(path.read_bytes())
    except FileNotFoundError:
        return False
    except OSError:
        raise
    except Exception:
        return False
    key = record.get("private_key") if isinstance(record, dict) else None
    return isinstance(key, bytes) and len(key) == 32


async def _check_pair_record(service_cls, lockdown, path):
    """Asks the phone about the key in `path`: True when it knows it, False when it says it does
    not. Anything else raises, so a lost connection never counts as a refusal."""
    service = await _maybe_await(service_cls.create(lockdown))
    try:
        service.goat_record_path = path
        await _maybe_await(service.connect(autopair=False))
        if getattr(service, "client_cip", None) is not None:
            return True
        if service.goat_key_answer in _VERIFY_REJECTED:
            return False
        raise BridgeError(502, "upstream_error", "The device did not check the pairing. Try again.")
    finally:
        await _close_if_present(service)


async def _ensure_pair_record(service_cls, completed_error, lockdown):
    """Leaves a RemotePairing record the phone accepts, and touches a working one never.

    A new key is written to a file next to the record, checked over a new connection and only then
    moved over the record. A key the phone may already know is kept there and tried first next time.
    """
    probe = await _maybe_await(service_cls.create(lockdown))
    try:
        record = probe.pair_record_path
    finally:
        await _close_if_present(probe)
    # Not `remote_*`: the library reads every such file as a record.
    pending = record.with_name(f"goat-pending-{record.name}")
    if _usable_pair_record(pending):
        if await _check_pair_record(service_cls, lockdown, pending):
            os.replace(pending, record)
            return
    pending.unlink(missing_ok=True)
    if _usable_pair_record(record) and await _check_pair_record(service_cls, lockdown, record):
        return
    service = await _maybe_await(service_cls.create(lockdown))
    try:
        service.goat_record_path = pending
        await _maybe_await(service.connect(autopair=True))
    except Exception as exc:
        if completed_error is None or not isinstance(exc, completed_error):
            raise
    finally:
        await _close_if_present(service)
    if not await _check_pair_record(service_cls, lockdown, pending):
        pending.unlink(missing_ok=True)
        raise BridgeError(502, "upstream_error", "The device did not keep the new pairing. Try again.")
    os.replace(pending, record)


async def _may_request_trust(client):
    """Whether the phone may be asked for trust without the person asking for a new one: only when
    this machine has no record of it, or the phone itself says it does not know this machine."""
    if getattr(client, "pair_record", None) is None:
        # The library also forgets the record when TLS ends early, which a dropped cable does too.
        await _maybe_await(client.fetch_pair_record())
        return client.pair_record is None
    try:
        await _maybe_await(client._request(
            "StartSession", {"HostID": client.host_id, "SystemBUID": client.system_buid}))
    except Exception as exc:
        return any(cls.__name__ == "InvalidHostIDError" for cls in type(exc).__mro__)
    return False


async def _open_pairing_lockdown(factory, serial, renew_trust):
    """A trusted USB lockdown session for pairing. `renew_trust` is the person's own request to
    replace a trust that this machine still has a record of."""
    kwargs = {"serial": serial, "autopair": False, "connection_type": "USB"}
    try:
        if not kwargs.keys() <= inspect.signature(factory).parameters.keys():
            raise TypeError("Missing explicit lockdown controls")
    except (TypeError, ValueError) as exc:
        raise BridgeError(503, "sidecar_unavailable", "Explicit pairing controls unavailable") from exc
    client = await _maybe_await(factory(**kwargs))
    try:
        actual = getattr(client, "udid", None)
        if isinstance(actual, str) and actual.upper() != serial.upper():
            raise _pairing_required()
        if getattr(client, "paired", None) is True and isinstance(actual, str):
            kept, client = client, None
            return kept
        if not renew_trust and not await _may_request_trust(client):
            raise BridgeError(409, "pairing_required",
                              "The device did not confirm the trust this computer has. Reconnect the "
                              "cable and try again, or renew the trust.")
    finally:
        await _close_if_present(client)
    return await _create_usbmux_lockdown(factory, serial=serial, autopair=True)


async def capture_ax_with_visuals(service, capture, ax_include_frames=False, toggle_timeout=2.0):
    if not ax_include_frames:
        return await _maybe_await(capture())
    try:
        await asyncio.wait_for(_maybe_await(service.set_show_visuals(True)), timeout=toggle_timeout)
        return await _maybe_await(capture())
    finally:
        with contextlib.suppress(asyncio.TimeoutError, Exception):
            await asyncio.wait_for(_maybe_await(service.set_show_visuals(False)), timeout=toggle_timeout)


async def _iter_audit_elements_bounded(audit, *, item_timeout, total_timeout):
    """Yield elements from AccessibilityAudit.iter_elements() with per-item and total timeouts."""
    loop = asyncio.get_running_loop()
    deadline = loop.time() + max(0.05, float(total_timeout))
    item_budget = max(0.05, float(item_timeout))
    init_timeout = min(item_budget, max(0.05, deadline - loop.time()))
    try:
        raw_iter = await asyncio.wait_for(_maybe_await(audit.iter_elements()), timeout=init_timeout)
    except asyncio.TimeoutError:
        return
    if hasattr(raw_iter, "__aiter__"):
        aiter = raw_iter.__aiter__()
        try:
            while True:
                remaining = deadline - loop.time()
                if remaining <= 0.0:
                    break
                try:
                    elem = await asyncio.wait_for(
                        aiter.__anext__(),
                        timeout=min(item_budget, remaining),
                    )
                except (StopAsyncIteration, asyncio.TimeoutError):
                    break
                yield elem
        finally:
            aclose = getattr(raw_iter, "aclose", None)
            if callable(aclose):
                with contextlib.suppress(asyncio.TimeoutError, Exception):
                    await asyncio.wait_for(_maybe_await(aclose()), timeout=1.0)
    else:
        for elem in raw_iter:
            if loop.time() >= deadline:
                break
            yield elem


def _clamp01(value):
    return max(0.0, min(1.0, float(value)))


def _normalize_bbox_dict(raw, width=None, height=None):
    """Validate and normalize a raw bbox/frame dict into normalized [0, 1] coordinates."""
    if not isinstance(raw, dict):
        return None
    try:
        x = float(raw.get("x", 0.0))
        y = float(raw.get("y", 0.0))
        w = float(raw.get("width", raw.get("w", 0.0)))
        h = float(raw.get("height", raw.get("h", 0.0)))
    except (TypeError, ValueError):
        return None
    if not all(math.isfinite(v) for v in (x, y, w, h)) or w <= 0.0 or h <= 0.0:
        return None
    if max(x + w, y + h, w, h) > 1.001:
        if not width or not height or width <= 1 or height <= 1:
            return None
        x, y, w, h = x / float(width), y / float(height), w / float(width), h / float(height)
    x = _clamp01(x)
    y = _clamp01(y)
    w = _clamp01(min(w, 1.0 - x))
    h = _clamp01(min(h, 1.0 - y))
    if w <= 0.0 or h <= 0.0:
        return None
    return {"x": round(x, 6), "y": round(y, 6), "width": round(w, 6), "height": round(h, 6)}


def _extract_native_ax_bbox(elem, width=None, height=None):
    if isinstance(elem, dict):
        for key in ("bbox", "frame", "rect", "bounds"):
            norm = _normalize_bbox_dict(elem.get(key), width=width, height=height)
            if norm is not None:
                return norm
        return None
    for attr in ("bbox", "frame", "rect", "bounds"):
        val = getattr(elem, attr, None)
        if isinstance(val, dict):
            norm = _normalize_bbox_dict(val, width=width, height=height)
            if norm is not None:
                return norm
        elif val is not None and all(hasattr(val, k) for k in ("x", "y", "width", "height")):
            norm = _normalize_bbox_dict(
                {"x": val.x, "y": val.y, "width": val.width, "height": val.height},
                width=width,
                height=height,
            )
            if norm is not None:
                return norm
    return None


def extract_ax_highlight_bbox(before_png, after_png, max_dim=256):
    """Recover a normalized accessibility focus box by diffing before/after highlight screenshots.

    Uses a two-pass pixel detector on RGB frames:
    1. Primary green-excess highlight pass (`dG - (dR + dB)/2 >= 8` and `dG >= 6`).
    2. Chromatic/luminance fallback (`|dR| + |dG| + |dB| >= 48`) when green-excess is sparse.
    Returns the largest connected component's normalized bounding box or `None`.
    """
    if not before_png or not after_png:
        return None
    try:
        from PIL import Image
    except ImportError:
        return None
    try:
        before_img = Image.open(io.BytesIO(before_png)).convert("RGB")
        after_img = Image.open(io.BytesIO(after_png)).convert("RGB")
    except Exception:
        return None
    if before_img.size != after_img.size or before_img.size[0] <= 0 or before_img.size[1] <= 0:
        return None
    orig_w, orig_h = before_img.size
    longest = max(orig_w, orig_h)
    if longest > max_dim:
        scale = max_dim / float(longest)
        gw = max(1, int(round(orig_w * scale)))
        gh = max(1, int(round(orig_h * scale)))
        resample = getattr(getattr(Image, "Resampling", Image), "BILINEAR", 2)
        before_img = before_img.resize((gw, gh), resample)
        after_img = after_img.resize((gw, gh), resample)
    else:
        gw, gh = orig_w, orig_h
    before_px = list(before_img.getdata())
    after_px = list(after_img.getdata())
    total = gw * gh
    if total == 0:
        return None

    primary = bytearray(total)
    primary_count = 0
    for idx in range(total):
        r0, g0, b0 = before_px[idx]
        r1, g1, b1 = after_px[idx]
        dr = r1 - r0
        dg = g1 - g0
        db = b1 - b0
        if dg >= 6 and (dg - (dr + db) * 0.5) >= 8.0:
            primary[idx] = 1
            primary_count += 1

    mask = primary
    if primary_count < 4:
        fallback = bytearray(total)
        fallback_count = 0
        for idx in range(total):
            r0, g0, b0 = before_px[idx]
            r1, g1, b1 = after_px[idx]
            if abs(r1 - r0) + abs(g1 - g0) + abs(b1 - b0) >= 48:
                fallback[idx] = 1
                fallback_count += 1
        if fallback_count < 2:
            return None
        mask = fallback

    visited = bytearray(total)
    best = None
    for start in range(total):
        if not mask[start] or visited[start]:
            continue
        visited[start] = 1
        q = deque([start])
        count = 0
        min_x = gw
        min_y = gh
        max_x = -1
        max_y = -1
        while q:
            cur = q.popleft()
            count += 1
            cy, cx = divmod(cur, gw)
            if cx < min_x:
                min_x = cx
            if cx > max_x:
                max_x = cx
            if cy < min_y:
                min_y = cy
            if cy > max_y:
                max_y = cy
            if cx > 0:
                nxt = cur - 1
                if mask[nxt] and not visited[nxt]:
                    visited[nxt] = 1
                    q.append(nxt)
            if cx + 1 < gw:
                nxt = cur + 1
                if mask[nxt] and not visited[nxt]:
                    visited[nxt] = 1
                    q.append(nxt)
            if cy > 0:
                nxt = cur - gw
                if mask[nxt] and not visited[nxt]:
                    visited[nxt] = 1
                    q.append(nxt)
            if cy + 1 < gh:
                nxt = cur + gw
                if mask[nxt] and not visited[nxt]:
                    visited[nxt] = 1
                    q.append(nxt)
        if count < 2:
            continue
        box_area = (max_x - min_x + 1) * (max_y - min_y + 1)
        if box_area > total * 0.95:
            continue
        if best is None or count > best[0]:
            best = (count, min_x, min_y, max_x, max_y)

    if best is None:
        return None
    _, min_x, min_y, max_x, max_y = best
    x = _clamp01(min_x / float(gw))
    y = _clamp01(min_y / float(gh))
    w = _clamp01(min((max_x - min_x + 1) / float(gw), 1.0 - x))
    h = _clamp01(min((max_y - min_y + 1) / float(gh), 1.0 - y))
    if w <= 0.0 or h <= 0.0:
        return None
    return {"x": round(x, 6), "y": round(y, 6), "width": round(w, 6), "height": round(h, 6)}


def parse_rtp(packet):
    if len(packet) < 12 or packet[0] >> 6 != 2:
        raise ValueError("invalid RTP header")
    cc = packet[0] & 15
    offset = 12 + cc * 4
    if offset > len(packet):
        raise ValueError("truncated CSRC list")
    if packet[0] & 0x10:
        if offset + 4 > len(packet):
            raise ValueError("truncated RTP extension")
        words = int.from_bytes(packet[offset + 2:offset + 4], "big")
        offset += 4 + words * 4
        if offset > len(packet):
            raise ValueError("truncated RTP extension data")
    end = len(packet)
    if packet[0] & 0x20:
        pad = packet[-1]
        if not pad or pad > end - offset:
            raise ValueError("invalid RTP padding")
        end -= pad
    if offset >= end:
        raise ValueError("empty RTP payload")
    seq, timestamp, ssrc = struct.unpack_from("!HII", packet, 2)
    return {"sequence": seq, "timestamp": timestamp, "ssrc": ssrc,
            "marker": bool(packet[1] & 0x80), "payload_type": packet[1] & 127,
            "payload": packet[offset:end]}


def _nal_type(nal):
    if len(nal) < 2 or nal[0] & 0x80 or not (nal[1] & 7):
        raise ValueError("invalid HEVC NAL header")
    return (nal[0] >> 1) & 63


def _strip_trailer(nal):
    return nal[:-len(DISPLAYSERVICE_NAL_TRAILER)] if nal.endswith(DISPLAYSERVICE_NAL_TRAILER) else nal


class RtpTimestampUnwrapper:
    """Unwraps 32-bit RTP timestamps into monotonic 64-bit ticks (24,000 Hz displayservice clock)."""

    def __init__(self, clock_hz=DISPLAYSERVICE_RTP_CLOCK_HZ):
        self.clock_hz = clock_hz
        self.last_raw = None
        self.unwrapped = 0

    def unwrap_ticks(self, raw_ts):
        raw = int(raw_ts) & 0xFFFFFFFF
        if self.last_raw is None:
            self.last_raw = raw
            self.unwrapped = raw
            return self.unwrapped
        delta = (raw - self.last_raw) & 0xFFFFFFFF
        if delta < 0x80000000:
            self.unwrapped += delta
            self.last_raw = raw
            return self.unwrapped
        back = (self.last_raw - raw) & 0xFFFFFFFF
        return max(0, self.unwrapped - back)

    def unwrap_to_us(self, raw_ts):
        ticks = self.unwrap_ticks(raw_ts)
        return (ticks * 1_000_000) // self.clock_hz


class RtpReorderBuffer:
    """Bounded 128-packet, deadline-bounded RTP sequence reorder buffer for UDP jitter tolerance."""

    def __init__(self, max_packets=MAX_RTP_REORDER_PACKETS, max_delay_secs=DEFAULT_RTP_REORDER_DELAY_SECS, clock=None):
        self.max_packets = max(2, int(max_packets))
        self.max_delay_secs = max(0.0, float(max_delay_secs))
        self._clock = clock if clock is not None else (lambda: time.monotonic())
        self.ssrc = None
        self.expected_seq = None
        self.buffered = {}

    def reset(self):
        self.ssrc = None
        self.expected_seq = None
        self.buffered.clear()

    def push(self, packet):
        if len(packet) < 12:
            return [packet]
        seq = struct.unpack_from("!H", packet, 2)[0]
        ssrc = struct.unpack_from("!I", packet, 8)[0]
        now = self._clock()
        out = []
        if self.ssrc is not None and ssrc != self.ssrc:
            out.extend(self.flush_all())
            self.expected_seq = None
        self.ssrc = ssrc
        if self.expected_seq is None:
            self.expected_seq = seq + 1
            out.append(packet)
            return out
        expected_u16 = self.expected_seq & 0xFFFF
        forward = (seq - expected_u16) & 0xFFFF
        if forward == 0:
            out.append(packet)
            nxt = self.expected_seq + 1
            while nxt in self.buffered:
                _, pkt = self.buffered.pop(nxt)
                out.append(pkt)
                nxt += 1
            self.expected_seq = nxt
            out.extend(self.flush_expired(now))
            return out
        if forward >= 0x8000:
            out.extend(self.flush_expired(now))
            return out
        key = self.expected_seq + forward
        if key not in self.buffered:
            self.buffered[key] = (now, packet)
        if len(self.buffered) > self.max_packets:
            out.extend(self.flush_next())
        out.extend(self.flush_expired(now))
        return out

    def time_until_deadline(self):
        if not self.buffered:
            return None
        oldest_key = min(self.buffered)
        inserted_at, _ = self.buffered[oldest_key]
        remaining = self.max_delay_secs - (self._clock() - inserted_at)
        return max(0.0, remaining)

    def flush_expired(self, now=None):
        if not self.buffered:
            return []
        if now is None:
            now = self._clock()
        out = []
        while self.buffered:
            oldest_key = min(self.buffered)
            inserted_at, _ = self.buffered[oldest_key]
            if (now - inserted_at) >= self.max_delay_secs:
                out.extend(self.flush_next())
            else:
                break
        return out

    def flush_next(self):
        if not self.buffered:
            return []
        nxt = min(self.buffered)
        out = []
        while nxt in self.buffered:
            _, pkt = self.buffered.pop(nxt)
            out.append(pkt)
            nxt += 1
        self.expected_seq = nxt
        return out

    def flush_all(self):
        if not self.buffered:
            return []
        keys = sorted(self.buffered)
        out = [self.buffered.pop(k)[1] for k in keys]
        self.expected_seq = keys[-1] + 1
        return out


class HevcRtpDepacketizer:
    """RFC 7798 non-interleaved RTP, with DONL disabled by negotiation.

    feed() returns an access unit (timestamp, list of NAL bytes) on a marker,
    otherwise None.  Loss discards the entire affected access unit.
    """
    def __init__(self):
        self.sequence = None
        self.ssrc = None
        self.timestamp = None
        self.nals = []
        self.size = 0
        self.fu = None
        self.corrupt = False
        self.needs_pli = False
        self.loss_event = False
        self.parameter_sets = {}
        self.param_revision = 0

    def _lose(self):
        self.corrupt = True
        self.needs_pli = True
        self.loss_event = True
        self.nals = []
        self.size = 0
        self.fu = None

    def take_loss_event(self):
        fired = self.loss_event
        self.loss_event = False
        return fired

    def _add(self, nal):
        kind = _nal_type(nal)
        self.size += len(nal)
        if self.size > MAX_AU_BYTES:
            raise ValueError("access unit too large")
        self.nals.append(nal)
        if kind in (32, 33, 34):
            if self.parameter_sets.get(kind) != nal:
                self.parameter_sets[kind] = nal
                self.param_revision += 1

    def feed(self, packet):
        try:
            p = parse_rtp(packet)
        except ValueError:
            self._lose()
            raise
        if self.ssrc is not None and p["ssrc"] != self.ssrc:
            self._lose()
            self.timestamp = None
            self.sequence = None
        self.ssrc = p["ssrc"]
        prev_ts_open = self.timestamp is not None and p["timestamp"] != self.timestamp
        if prev_ts_open:
            if self.nals or self.fu or self.corrupt:
                self.needs_pli = True
                self.loss_event = True
            self.nals, self.size, self.fu, self.corrupt = [], 0, None, False
        self.timestamp = p["timestamp"]
        data = p["payload"]
        seq_gap = self.sequence is not None and p["sequence"] != ((self.sequence + 1) & 0xffff)
        self.sequence = p["sequence"]
        if seq_gap:
            # If the previous AU's marker was lost and this new timestamp begins cleanly
            # with a parameter set or IRAP start, preserve the new AU while still signaling loss.
            preserve_clean_irap = False
            if prev_ts_open and len(data) >= 2:
                pkt_kind = (data[0] >> 1) & 63
                if pkt_kind in _IRAP_NAL_TYPES or pkt_kind in (32, 33, 34, 48):
                    preserve_clean_irap = True
                elif pkt_kind == 49 and len(data) >= 4 and (data[2] & 0x80) and ((data[2] & 63) in _IRAP_NAL_TYPES):
                    preserve_clean_irap = True
            if preserve_clean_irap:
                self.needs_pli = True
                self.loss_event = True
            else:
                self._lose()
        try:
            kind = _nal_type(data)
            if not self.corrupt:
                if kind <= 47:
                    if self.fu is not None:
                        raise ValueError("unfinished FU")
                    self._add(_strip_trailer(data))
                elif kind == 48:
                    if self.fu is not None:
                        raise ValueError("unfinished FU")
                    pos = 2
                    count = 0
                    while pos < len(data):
                        if pos + 2 > len(data):
                            raise ValueError("truncated AP length")
                        length = int.from_bytes(data[pos:pos + 2], "big")
                        pos += 2
                        if length < 2 or pos + length > len(data):
                            raise ValueError("invalid AP length")
                        member = _strip_trailer(data[pos:pos + length])
                        if _nal_type(member) >= 48:
                            raise ValueError("nested packetization unit")
                        self._add(member)
                        count += 1
                        pos += length
                    if count < 2:
                        raise ValueError("AP requires at least two NAL units")
                elif kind == 49:
                    if len(data) < 4:
                        raise ValueError("truncated FU")
                    header = data[2]
                    start, end = bool(header & 128), bool(header & 64)
                    inner = header & 63
                    if inner >= 48 or (start and end):
                        raise ValueError("invalid FU header")
                    reconstructed = bytes([(data[0] & 0x81) | (inner << 1), data[1]])
                    if start:
                        if self.fu is not None:
                            raise ValueError("overlapping FU")
                        self.fu = bytearray(reconstructed + data[3:])
                    else:
                        if self.fu is None or self.fu[:2] != reconstructed:
                            raise ValueError("orphan FU")
                        self.fu.extend(data[3:])
                    if len(self.fu) + self.size > MAX_AU_BYTES:
                        raise ValueError("access unit too large")
                    if end:
                        self._add(_strip_trailer(bytes(self.fu)))
                        self.fu = None
                else:
                    raise ValueError("unsupported HEVC packetization type")
            if p["marker"]:
                if self.fu is not None:
                    raise ValueError("incomplete FU at marker")
                result = None if self.corrupt or not self.nals else (self.timestamp, self.nals)
                if result is not None and any(_nal_type(n) in _IRAP_NAL_TYPES for n in result[1]):
                    # A clean IRAP satisfies any pending PLI request.
                    self.needs_pli = False
                self.nals, self.size, self.corrupt = [], 0, False
                self.timestamp = None
                return result
            return None
        except ValueError:
            self._lose()
            raise


def _parse_sps_chroma_and_bit_depth(rbsp):
    """Parse chroma_format_idc and luma/chroma bit_depth_minus8 from SPS RBSP; defaults to 4:2:0 8-bit."""
    chroma_format_idc = 1
    bit_depth_luma_minus8 = 0
    bit_depth_chroma_minus8 = 0
    pos = 0
    total_bits = len(rbsp) * 8

    def read_bits(count):
        nonlocal pos
        if pos + count > total_bits:
            raise IndexError("truncated SPS")
        val = 0
        for _ in range(count):
            val = (val << 1) | ((rbsp[pos >> 3] >> (7 - (pos & 7))) & 1)
            pos += 1
        return val

    def read_ue():
        zeros = 0
        while read_bits(1) == 0:
            zeros += 1
            if zeros > 30:
                raise ValueError("invalid exp-golomb")
        return ((1 << zeros) - 1) + (read_bits(zeros) if zeros else 0)

    try:
        read_bits(4)  # sps_video_parameter_set_id
        max_sub_layers_minus1 = read_bits(3)
        read_bits(1)  # sps_temporal_id_nesting_flag
        read_bits(96)  # profile_tier_level fixed 12 bytes
        flags = [(read_bits(1), read_bits(1)) for _ in range(max_sub_layers_minus1)]
        if max_sub_layers_minus1 > 0:
            for _ in range(max_sub_layers_minus1, 8):
                read_bits(2)
        for prof, lvl in flags:
            if prof:
                read_bits(88)
            if lvl:
                read_bits(8)
        read_ue()  # sps_seq_parameter_set_id
        chroma = read_ue()
        if chroma == 3:
            read_bits(1)  # separate_colour_plane_flag
        read_ue()  # pic_width_in_luma_samples
        read_ue()  # pic_height_in_luma_samples
        if read_bits(1):  # conformance_window_flag
            read_ue()
            read_ue()
            read_ue()
            read_ue()
        luma = read_ue()
        chroma_bd = read_ue()
        chroma_format_idc = chroma & 3
        bit_depth_luma_minus8 = luma & 7
        bit_depth_chroma_minus8 = chroma_bd & 7
    except (IndexError, ValueError):
        pass
    return chroma_format_idc, bit_depth_luma_minus8, bit_depth_chroma_minus8


def build_hvcc_config(vps, sps, pps):
    """Construct hvcC from SPS profile_tier_level and chroma/bit-depth fields."""
    for kind, nal in ((32, vps), (33, sps), (34, pps)):
        if _nal_type(nal) != kind or len(nal) > 65535:
            raise ValueError("invalid HEVC parameter set")
    # profile_tier_level follows the first SPS byte after the NAL header.
    rbsp = bytearray()
    zeros = 0
    body = sps[2:]
    body_len = len(body)
    for idx, byte in enumerate(body):
        nxt = body[idx + 1] if idx + 1 < body_len else None
        if zeros >= 2 and byte == 3 and nxt is not None and nxt <= 3:
            zeros = 0
            continue
        rbsp.append(byte)
        zeros = zeros + 1 if byte == 0 else 0
    if len(rbsp) < 13:
        raise ValueError("truncated SPS profile_tier_level")
    max_sub_layers = (rbsp[0] >> 1) & 7
    temporal_nested = rbsp[0] & 1
    chroma_fmt, luma_bd, chroma_bd = _parse_sps_chroma_and_bit_depth(rbsp)
    config = bytearray(b"\x01" + bytes(rbsp[1:13]))
    config.extend(bytes([
        0xF0,
        0x00,
        0xFC,
        0xFC | (chroma_fmt & 3),
        0xF8 | (luma_bd & 7),
        0xF8 | (chroma_bd & 7),
        0x00,
        0x00,
    ]))
    config.append((((max_sub_layers + 1) & 7) << 3) | ((temporal_nested & 1) << 2) | 3)
    config.append(3)
    for kind, nal in ((32, vps), (33, sps), (34, pps)):
        config.extend(bytes([kind]) + b"\x00\x01" + struct.pack("!H", len(nal)) + nal)
    return bytes(config)


def length_prefixed_nals(nals):
    return b"".join(struct.pack("!I", len(nal)) + nal for nal in nals)


def ghev_envelope(payload, timestamp_us, flags=0):
    if not 0 <= timestamp_us < 2**64 or not 0 <= flags <= 255:
        raise ValueError("invalid GHEV header")
    return b"GHEV" + bytes([1, flags, 0, 0]) + struct.pack("!Q", timestamp_us) + payload


# Runtime dependencies are imported here; optional device and imaging libraries
# must remain lazy so protocol primitives can be used without them.
import base64
import hashlib
import hmac
import io
import ipaddress
import importlib.util
import json
import os
import plistlib
import shutil
import socket
import sys
import time
import uuid
from urllib.parse import parse_qsl, unquote, urlsplit


_LAN_NETWORKS = tuple(ipaddress.ip_network(network) for network in (
    '10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16',
    '169.254.0.0/16', 'fe80::/10', 'fc00::/7',
))
# Addresses a tailnet hands out. The IPv6 block lies inside the private range above.
_TAILNET_V4 = ipaddress.ip_network('100.64.0.0/10')
_TAILNET_V6 = ipaddress.ip_network('fd7a:115c:a1e0::/48')
# Its own services: DNS, and the range kept for service addresses.
_TAILNET_SERVICES = tuple(ipaddress.ip_network(n) for n in ('100.100.100.100/32', '100.115.92.0/23'))
_LAN_DIAGNOSTIC = ('iOS kernel requires same-LAN/router or USB for CoreDevice RemotePairing; '
                   'connect from a LAN-local GOAT 2 host and access remotely via Pen 2 mesh')


def validate_lan_wifi_host(host):
    if not isinstance(host, str) or '%' in host:
        raise BridgeError(400, "remote_vpn_blocked", _LAN_DIAGNOSTIC)
    try:
        address = ipaddress.ip_address(host)
    except ValueError:
        raise BridgeError(400, "remote_vpn_blocked", _LAN_DIAGNOSTIC) from None
    if address.version == 6 and address in _TAILNET_V6:
        raise BridgeError(400, "remote_vpn_blocked", _LAN_DIAGNOSTIC)
    if not any(address.version == network.version and address in network for network in _LAN_NETWORKS):
        raise BridgeError(400, "remote_vpn_blocked", _LAN_DIAGNOSTIC)
    return host


def validate_tailnet_host(host):
    """A canonical tailnet device address. Only the host process may name one: it checked that the
    address belongs to an online iPhone or iPad of its own tailnet."""
    try:
        address = ipaddress.IPv4Address(host) if isinstance(host, str) else None
    except ValueError:
        address = None
    if address is None or address not in _TAILNET_V4 or any(address in net for net in _TAILNET_SERVICES):
        raise BridgeError(400, "remote_vpn_blocked", _LAN_DIAGNOSTIC)
    return str(address)


def validate_port(value):
    text = str(value) if isinstance(value, (int, str)) and not isinstance(value, bool) else ""
    if not text.isascii() or not text.isdigit() or not 1 <= int(text) <= 65535:
        raise ValueError("invalid port")
    return int(text)


def assert_offer_omits_vrae0(avc_features):
    if avc_features is None:
        return
    if not isinstance(avc_features, str):
        raise ValueError('avc_features must be a string')
    if re.search(r'(?<![A-Za-z0-9_])VRAE\s*:\s*0(?![0-9])', avc_features, re.IGNORECASE):
        raise ValueError('VRAE:0 is not supported')


def build_display_stream_options(avc_features=None):
    # DisplayService constructs the protobuf offer. Its supported API does not
    # accept custom AVC features, so never silently discard a custom offer.
    assert_offer_omits_vrae0(avc_features)
    if avc_features is not None:
        raise ValueError('custom AVC features are not supported by DisplayService')
    return {}


def build_rtcp_rr(sender_ssrc, source_ssrc=None, fraction_lost=0, cumulative_lost=0,
                  highest_sequence=0, jitter=0, lsr=0, dlsr=0):
    if source_ssrc is None:
        return struct.pack("!BBHI", 0x80, 201, 1, sender_ssrc)
    if not 0 <= fraction_lost <= 255 or not -(1 << 23) <= cumulative_lost < (1 << 23):
        raise ValueError("invalid loss counters")
    lost = (fraction_lost << 24) | (cumulative_lost & 0xffffff)
    return struct.pack("!BBHIIIIIII", 0x81, 201, 7, sender_ssrc, source_ssrc,
                       lost, highest_sequence, jitter, lsr, dlsr)


class RtcpFeedbackController:
    def __init__(self, interval=1.0, clock=time.monotonic):
        self.interval = max(1.0, interval)
        self.clock = clock
        self.last_feedback = None

    def allow(self):
        now = self.clock()
        if self.last_feedback is not None and now - self.last_feedback < self.interval:
            return False
        self.last_feedback = now
        return True

    def pli(self, sender_ssrc, media_ssrc):
        if not self.allow():
            return None
        return struct.pack("!BBHII", 0x81, 206, 2, sender_ssrc, media_ssrc)

    def fir(self, sender_ssrc, media_ssrc, sequence):
        if not self.allow():
            return None
        return struct.pack("!BBHIIIB3s", 0x84, 206, 4, sender_ssrc, 0,
                           media_ssrc, sequence & 255, b"\0\0\0")


def compute_frame_diff_ratio(previous, current, status_bar_fraction=0.0):
    """Pixel difference ratio for equally sized Pillow images or PNG bytes."""
    from PIL import Image, ImageChops
    import io
    if not math.isfinite(status_bar_fraction) or not 0 <= status_bar_fraction < 1:
        raise ValueError("invalid status bar fraction")
    if isinstance(previous, (bytes, bytearray)):
        previous = Image.open(io.BytesIO(previous))
    if isinstance(current, (bytes, bytearray)):
        current = Image.open(io.BytesIO(current))
    previous, current = previous.convert("RGB"), current.convert("RGB")
    if previous.size != current.size or not previous.width or not previous.height:
        raise ValueError("frames have different or empty dimensions")
    top = int(previous.height * status_bar_fraction)
    box = (0, top, previous.width, previous.height)
    diff = ImageChops.difference(previous.crop(box), current.crop(box)).convert("RGB")
    return sum(1 for pixel in diff.getdata() if pixel != (0, 0, 0)) / (diff.width * diff.height)


_WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
_WEBCODECS_FLAG_KEYFRAME = 0x01
_WEBCODECS_FLAG_HAS_PARAM_SETS = 0x02
_WEBCODECS_FLAG_DISCONTINUITY = 0x04
_WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED = 0x08
_IRAP_NAL_TYPES = frozenset(range(16, 24))
_NAMED_BUTTONS = {
    "home": (0x0C, 0x40, 0.05),
    "lock": (0x0C, 0x30, 0.05),
    "volume-up": (0x0C, 0xE9, 0.05),
    "volume-down": (0x0C, 0xEA, 0.05),
    "mute": (0x0C, 0xE2, 0.05),
    "siri": (0x0C, 0xCF, 1.0),
}
_HID_MODIFIER_ALIASES = {
    "shift": "shift",
    "shiftleft": "shift",
    "shiftright": "shift",
    "ctrl": "ctrl",
    "control": "ctrl",
    "controlleft": "ctrl",
    "controlright": "ctrl",
    "alt": "alt",
    "altleft": "alt",
    "altright": "alt",
    "option": "alt",
    "opt": "alt",
    "command": "command",
    "cmd": "command",
    "meta": "command",
    "metaleft": "command",
    "metaright": "command",
    "os": "command",
    "super": "command",
}
_HID_KEY_ALIASES = {
    "enter": "enter",
    "return": "enter",
    "numpadenter": "enter",
    "escape": "escape",
    "esc": "escape",
    "backspace": "backspace",
    "bs": "backspace",
    "tab": "tab",
    "space": "space",
    "spacebar": "space",
    "up": "up",
    "arrowup": "up",
    "down": "down",
    "arrowdown": "down",
    "left": "left",
    "arrowleft": "left",
    "right": "right",
    "arrowright": "right",
    "delete": "delete",
    "del": "delete",
    "forwarddelete": "delete",
    "insert": "insert",
    "ins": "insert",
    "home": "home",
    "end": "end",
    "pageup": "pageup",
    "pgup": "pageup",
    "pagedown": "pagedown",
    "pgdn": "pagedown",
    "capslock": "capslock",
    "volumeup": "volume-up",
    "audiovolumeup": "volume-up",
    "volumedown": "volume-down",
    "audiovolumedown": "volume-down",
    "mute": "mute",
    "volumemute": "mute",
    "audiovolumemute": "mute",
    "lock": "lock",
    "power": "lock",
    "sleep": "lock",
    "lockscreen": "lock",
    "siri": "siri",
    **{f"f{n}": f"f{n}" for n in range(1, 13)},
}
_HARDWARE_BUTTON_ALIASES = {
    "home": "home",
    "homebutton": "home",
    "apphome": "home",
    "lock": "lock",
    "power": "lock",
    "sleep": "lock",
    "lockscreen": "lock",
    "volumeup": "volume-up",
    "audiovolumeup": "volume-up",
    "volumedown": "volume-down",
    "audiovolumedown": "volume-down",
    "mute": "mute",
    "volumemute": "mute",
    "audiovolumemute": "mute",
    "siri": "siri",
}
_HARDWARE_KEYPRESS_BUTTONS = frozenset(("lock", "volume-up", "volume-down", "mute", "siri"))


def _compact_token(value):
    return re.sub(r"[\s_-]+", "", str(value).strip().lower())


def normalize_hid_modifier(modifier):
    compact = _compact_token(modifier)
    return _HID_MODIFIER_ALIASES.get(compact, str(modifier).strip().lower())


def normalize_hid_key(key):
    raw = str(key)
    if raw == " ":
        return "space"
    if raw in ("\r", "\n"):
        return "enter"
    if raw == "\t":
        return "tab"
    if len(raw) == 1:
        return raw
    compact = _compact_token(raw)
    return _HID_KEY_ALIASES.get(compact, raw.strip())


def normalize_hardware_button(name):
    return _HARDWARE_BUTTON_ALIASES.get(_compact_token(name))


def normalize_stream_format(stream_fmt):
    if stream_fmt is None or str(stream_fmt).strip() == "":
        return "hvcc"
    low = str(stream_fmt).strip().lower()
    if low in ("hvcc", "annexb", "mjpeg"):
        return low
    raise BridgeError(400, "invalid_input", "Unsupported stream format")


class BridgeError(Exception):
    def __init__(self, status, code, message):
        super().__init__(message)
        self.status = status
        self.code = code
        self.message = message


def annexb_nals(nals, parameter_sets=None, emitted_irap_ts=None, timestamp=None):
    """Format NALUs as Annex-B, prepending missing cached VPS/SPS/PPS at most once per IRAP picture."""
    has_irap = any(_nal_type(n) in _IRAP_NAL_TYPES for n in nals)
    present_ps = {_nal_type(n) for n in nals if _nal_type(n) in (32, 33, 34)}
    out = bytearray()
    has_param_sets = bool(present_ps)
    if has_irap and parameter_sets and (timestamp is None or emitted_irap_ts != timestamp):
        if all(k in parameter_sets for k in (32, 33, 34)):
            for k in (32, 33, 34):
                if k not in present_ps:
                    out.extend(b"\x00\x00\x00\x01" + parameter_sets[k])
            has_param_sets = True
            emitted_irap_ts = timestamp
    for nal in nals:
        if _nal_type(nal) in (32, 33, 34):
            has_param_sets = True
        out.extend(b"\x00\x00\x00\x01" + nal)
    return bytes(out), has_irap, has_param_sets, emitted_irap_ts


def overlay_grid_png(png_bytes, divisions=4):
    """Overlay a subtle normalized coordinate grid onto PNG bytes using Pillow."""
    from PIL import Image, ImageDraw
    img = Image.open(io.BytesIO(png_bytes)).convert("RGBA")
    draw = ImageDraw.Draw(img)
    w, h = img.size
    for i in range(1, divisions):
        x = int(w * i / divisions)
        y = int(h * i / divisions)
        draw.line([(x, 0), (x, h)], fill=(255, 80, 80, 140), width=1)
        draw.line([(0, y), (w, y)], fill=(255, 80, 80, 140), width=1)
    buf = io.BytesIO()
    img.convert("RGB").save(buf, format="PNG")
    return buf.getvalue()


async def run_optional_ocr(png_bytes, width, height):
    """Adaptive OCR via optional `tesseract` CLI; degrades cleanly when absent.

    Runs inside the out-of-process Python sidecar (separate address space from the
    Rust host) with explicit `close_fds=True`, bounded timeout, and forced reap.
    """
    exe = shutil.which("tesseract")
    if not exe or width <= 0 or height <= 0:
        return [], False
    proc = None
    try:
        proc = await asyncio.create_subprocess_exec(
            exe,
            "stdin",
            "stdout",
            "--psm",
            "11",
            "tsv",
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
            close_fds=True,
        )
        stdout, _ = await asyncio.wait_for(proc.communicate(png_bytes), timeout=5.0)
    except (OSError, asyncio.TimeoutError):
        if proc is not None and proc.returncode is None:
            proc.kill()
            await proc.wait()
        return [], False
    if proc.returncode != 0:
        return [], False
    items = []
    lines = stdout.decode("utf-8", errors="ignore").splitlines()
    for line in lines[1:]:
        cols = line.split("\t")
        if len(cols) < 12:
            continue
        text = cols[11].strip()
        if not text:
            continue
        try:
            left, top, bw, bh = int(cols[6]), int(cols[7]), int(cols[8]), int(cols[9])
            conf = float(cols[10])
        except ValueError:
            continue
        if bw <= 0 or bh <= 0 or conf < 0:
            continue
        nx = max(0.0, min(1.0, left / width))
        ny = max(0.0, min(1.0, top / height))
        nw = max(0.0, min(1.0 - nx, bw / width))
        nh = max(0.0, min(1.0 - ny, bh / height))
        items.append({
            "label": text,
            "text": text,
            "role": "text",
            "bbox": {"x": nx, "y": ny, "width": nw, "height": nh},
            "center": [nx + nw / 2.0, ny + nh / 2.0],
            "source": "ocr",
            "confidence": round(min(1.0, conf / 100.0), 3),
        })
    return items, True


def match_ocr_and_ax_elements(ocr_items, ax_items):
    """Merge OCR and axAuditDaemon elements into deterministic `@e1..@eN` refs."""
    merged = []
    used_ocr = set()
    for ax in ax_items or []:
        bbox = ax.get("bbox") or {"x": 0.0, "y": 0.0, "width": 0.0, "height": 0.0}
        bw = float(bbox.get("width", 0.0))
        bh = float(bbox.get("height", 0.0))
        has_bbox = bw > 0.0 and bh > 0.0
        cx = float(bbox.get("x", 0.0)) + bw / 2.0
        cy = float(bbox.get("y", 0.0)) + bh / 2.0
        label = str(ax.get("label") or ax.get("text") or "")
        label_norm = label.strip().lower()
        matched_idx = None
        for idx, ocr in enumerate(ocr_items or []):
            if idx in used_ocr:
                continue
            if has_bbox:
                ocx, ocy = ocr["center"]
                if abs(ocx - cx) <= 0.06 and abs(ocy - cy) <= 0.06:
                    matched_idx = idx
                    break
            elif label_norm:
                ocr_label = str(ocr.get("label") or ocr.get("text") or "").strip().lower()
                if ocr_label == label_norm:
                    matched_idx = idx
                    break
        if matched_idx is not None:
            used_ocr.add(matched_idx)
            ocr = ocr_items[matched_idx]
            merged.append({
                "label": label or ocr["label"],
                "text": ocr["text"],
                "role": ax.get("role") or "element",
                "bbox": bbox if has_bbox else ocr["bbox"],
                "center": [cx, cy] if has_bbox else ocr["center"],
                "source": "matched",
                "confidence": ocr.get("confidence"),
            })
        else:
            merged.append({
                "label": label,
                "text": ax.get("text"),
                "role": ax.get("role") or "element",
                "bbox": bbox,
                "center": [max(0.0, min(1.0, cx)), max(0.0, min(1.0, cy))],
                "source": "ax",
                "confidence": None,
            })
    for idx, ocr in enumerate(ocr_items or []):
        if idx not in used_ocr:
            merged.append(dict(ocr))
    for i, item in enumerate(merged, start=1):
        item["refId"] = f"@e{i}"
    return merged


class _MjpegHevcTranscoder:
    """Persistent PyAV HEVC->JPEG decoder for `?format=mjpeg` streams."""

    def __init__(self):
        self._codec = None

    def reset(self):
        self._codec = None

    def decode_to_jpeg(self, hevc_bytes):
        try:
            import av
        except ImportError as exc:
            raise BridgeError(501, "mjpeg_unavailable", "PyAV (av) is not installed for MJPEG fallback") from exc
        if self._codec is None:
            self._codec = av.CodecContext.create("hevc", "r")
        for pkt in self._codec.parse(hevc_bytes):
            for frame in self._codec.decode(pkt):
                img = frame.to_image()
                buf = io.BytesIO()
                img.save(buf, format="JPEG", quality=80)
                return buf.getvalue()
        return None


def encode_mjpeg_frame_from_hevc(hevc_bytes):
    """Optional PyAV HEVC->JPEG transcode when client explicitly requests `?format=mjpeg`."""
    return _MjpegHevcTranscoder().decode_to_jpeg(hevc_bytes)


_INCALL_MARKERS = (
    "incoming call",
    "slide to answer",
    "accept call",
    "decline call",
    "수신 전화",
    "着信",
)
_LOCKSCREEN_BUNDLES = frozenset((
    "com.apple.springboard.lockscreen",
    "com.apple.springboard.cover-sheet",
))
_LOCKSCREEN_EXACT_LABELS = frozenset((
    "lock screen",
    "잠금 화면",
    "ロック画面",
))
_LOCKSCREEN_LABEL_MARKERS = (
    "swipe up to open",
    "swipe up to unlock",
    "press home to open",
    "press home to unlock",
    "slide to unlock",
    "enter passcode",
    "위로 쓸어올려 열기",
    "위로 쓸어올려 잠금 해제",
    "홈 버튼을 눌러 열기",
    "암호 입력",
    "上にスワイプして開く",
    "上にスワイプしてロック解除",
    "ホームボタンを押して開く",
    "パスコードを入力",
)
_LOCKSCREEN_IDENT_MARKERS = (
    "lockscreen",
    "lock-screen",
    "lock_screen",
    "coversheet",
    "cover-sheet",
    "cover_sheet",
    "sblockscreen",
    "cs_cover_sheet",
    "cs_passcode",
    "passcode-entry",
    "passcode_entry",
    "passcode-view",
    "passcode_view",
)


def _is_lockstate_unimplemented_error(exc):
    """True when CoreDevice DeviceInfoService.get_lockstate() is unimplemented (e.g. iOS 27.3 ActionError code 2)."""
    seen = set()
    while exc is not None and id(exc) not in seen:
        seen.add(id(exc))
        if isinstance(exc, (NotImplementedError, AttributeError, ImportError)):
            return True
        msg = f"{type(exc).__name__}: {exc}".lower()
        if "not implemented" in msg or "unimplemented" in msg:
            return True
        if "actionerror" in msg and ("code 2" in msg or "getlockstate" in msg):
            return True
        exc = exc.__cause__ or exc.__context__
    return False


def _is_lockdown_value_missing_error(exc):
    """True when Lockdown reports a key does not exist (e.g. MissingValueError: No such value)."""
    seen = set()
    while exc is not None and id(exc) not in seen:
        seen.add(id(exc))
        if isinstance(exc, KeyError):
            return True
        name = type(exc).__name__.lower()
        msg = str(exc).lower()
        if "missingvalue" in name or "no such value" in msg:
            return True
        exc = exc.__cause__ or exc.__context__
    return False


def _is_lockscreen_ax_element(bid_low, label_low, ident_low):
    if bid_low in _LOCKSCREEN_BUNDLES or "lockscreen" in bid_low or "cover-sheet" in bid_low or "coversheet" in bid_low:
        return True
    if label_low.strip() in _LOCKSCREEN_EXACT_LABELS:
        return True
    if any(m in label_low for m in _LOCKSCREEN_LABEL_MARKERS):
        return True
    if any(m in ident_low for m in _LOCKSCREEN_IDENT_MARKERS):
        return True
    return False


def _parse_lockstate(lock_state):
    """Fail-closed parser for CoreDevice `get_lockstate()` dicts and Lockdown lock values."""
    if isinstance(lock_state, bool):
        return lock_state
    if isinstance(lock_state, str):
        return lock_state.strip().lower() != "unlocked"
    if isinstance(lock_state, dict):
        for key in ("deviceLocked", "locked", "isLocked", "DeviceIsLocked", "screenLocked"):
            if key in lock_state:
                val = lock_state[key]
                if isinstance(val, bool):
                    return val
                if isinstance(val, int) and val in (0, 1):
                    return bool(val)
        for key in ("lockState", "LockState", "state"):
            if key in lock_state and isinstance(lock_state[key], str):
                return lock_state[key].strip().lower() != "unlocked"
    return True


def parse_lockstate_optional(lock_state):
    """Authoritative-or-unknown lock state for discovery.

    Returns True/False only when CoreDevice/Lockdown explicitly says so and None otherwise.
    Discovery never infers a lock from `PasswordProtected` (that only means a passcode exists);
    action paths keep using the fail-closed `_parse_lockstate`.
    """
    if lock_state is None:
        return None
    if isinstance(lock_state, bool):
        return lock_state
    if isinstance(lock_state, str):
        value = lock_state.strip().lower()
        if value == "unlocked":
            return False
        if value == "locked":
            return True
        return None
    if isinstance(lock_state, dict):
        for key in ("deviceLocked", "locked", "isLocked", "DeviceIsLocked", "screenLocked"):
            if key in lock_state:
                val = lock_state[key]
                if isinstance(val, bool):
                    return val
                if isinstance(val, int) and val in (0, 1):
                    return bool(val)
        for key in ("lockState", "LockState", "state"):
            if key in lock_state and isinstance(lock_state[key], str):
                return parse_lockstate_optional(lock_state[key])
    return None


_TRANSPORT_ERRNOS = frozenset((
    errno.EPIPE, errno.ECONNRESET, errno.ENOTCONN, errno.ECONNABORTED,
    errno.ECONNREFUSED, errno.EHOSTUNREACH, errno.ENETUNREACH, errno.ETIMEDOUT,
))
_TRANSPORT_ERROR_NAMES = (
    "ConnectionTerminated", "ConnectionAbort", "ConnectionClosed", "StreamClosed",
    "TunnelClosed", "NoDeviceConnected", "DeviceNotFound", "DeviceDisconnected", "BrokenPipe",
)


def looks_like_transport_failure(exc):
    """True when `exc` (or anything it was raised from) means the RSD tunnel is gone."""
    seen = set()
    while exc is not None and id(exc) not in seen:
        seen.add(id(exc))
        if isinstance(exc, (ConnectionError, asyncio.IncompleteReadError, EOFError)):
            return True
        if isinstance(exc, OSError) and exc.errno in _TRANSPORT_ERRNOS:
            return True
        name = type(exc).__name__
        if any(token in name for token in _TRANSPORT_ERROR_NAMES):
            return True
        exc = exc.__cause__ or exc.__context__
    return False


def classify_foreground_snapshot(
    lock_state,
    ax_elements,
    *,
    lock_state_unavailable=False,
    lock_state_source=None,
):
    """Fail-closed foreground, lock, and incoming-call classifier with iOS 27.3 AX fallback.

    - Tri-state lock parsing (`parse_lockstate_optional`):
      * Explicit `True` -> `locked=True` (always blocks).
      * Explicit `False` -> `locked=False` unless AX shows a lockscreen bundle/marker.
      * `None` -> fails closed (`locked=True`) EXCEPT when `lock_state_unavailable=True`
        (CoreDevice `get_lockstate()` unimplemented AND Lockdown lacks `LockState`/`DeviceIsLocked`)
        AND AX scan succeeded with non-empty elements and zero lockscreen bundles/markers
        (`locked=False`, `lockStateSource="ax_fallback"`, `lockStateUnavailable=True`).
    - Scans ALL accessibility elements (never trusts only the first element):
      * any `com.apple.InCallService` or incoming-call marker sets `incomingCallDetected=True`;
      * any lockscreen bundle or lockscreen AX marker sets `locked=True`;
      * any blocked bundle anywhere in `ax_elements` wins over unrelated allowed elements;
      * multiple distinct non-SpringBoard bundles fail closed (`bundleId=None`).
    """
    parsed_lock = parse_lockstate_optional(lock_state)
    ax_list = list(ax_elements) if ax_elements is not None else []

    incoming_call = False
    top_banner = False
    observed_bundles = []
    seen_bundles = []
    blocked_bundle = None
    ax_lockscreen_detected = False

    for elem in ax_list:
        bid = getattr(elem, "bundle_id", None) or (elem.get("bundleId") if isinstance(elem, dict) else None)
        bid_low = ""
        if bid:
            bid_str = str(bid).strip()
            bid_low = bid_str.lower()
            if bid_low == "com.apple.incallservice":
                incoming_call = True
            if bid_str and bid_str not in seen_bundles:
                seen_bundles.append(bid_str)
            if is_bundle_blocked(bid_str):
                blocked_bundle = bid_str
            if bid_low != "com.apple.springboard" and bid_str not in observed_bundles:
                observed_bundles.append(bid_str)
        label = str(
            getattr(elem, "label", None)
            or getattr(elem, "caption", None)
            or getattr(elem, "spoken_description", None)
            or (elem.get("label", "") if isinstance(elem, dict) else "")
            or (elem.get("caption", "") if isinstance(elem, dict) else "")
        ).lower()
        ident_parts = []
        for attr_name, dict_key in (("identifier", "identifier"), ("platform_identifier", "platformIdentifier")):
            val = getattr(elem, attr_name, None)
            if not val and isinstance(elem, dict):
                val = elem.get(dict_key) or elem.get(attr_name)
            if val:
                ident_parts.append(str(val).lower())
        ident = " ".join(ident_parts)
        if _is_lockscreen_ax_element(bid_low, label, ident):
            ax_lockscreen_detected = True
        if any(m in label or m in ident for m in _INCALL_MARKERS):
            incoming_call = True
        if "notification" in ident or "banner" in ident or "notification" in label:
            top_banner = True

    if parsed_lock is True:
        locked = True
        effective_source = lock_state_source or "lockstate"
        effective_unavailable = False
    elif ax_lockscreen_detected:
        locked = True
        effective_source = "ax_lockscreen"
        effective_unavailable = bool(lock_state_unavailable and parsed_lock is None)
    elif parsed_lock is False:
        locked = False
        effective_source = lock_state_source or "lockstate"
        effective_unavailable = False
    elif lock_state_unavailable and ax_elements is not None and len(ax_list) > 0:
        locked = False
        effective_source = "ax_fallback"
        effective_unavailable = True
    else:
        locked = True
        effective_source = "ax_empty_fail_closed" if (lock_state_unavailable and len(ax_list) == 0) else "unknown"
        effective_unavailable = bool(lock_state_unavailable)

    if blocked_bundle is not None:
        foreground_bundle = blocked_bundle
    elif len(observed_bundles) == 1:
        foreground_bundle = observed_bundles[0]
    else:
        # Zero bundles OR multiple conflicting app bundles -> fail closed (foreground_unknown).
        foreground_bundle = None

    return {
        "bundleId": foreground_bundle,
        # Every app that was named, for a caller that knows the person's own list. The pinned library
        # names none, so with protected apps the guards below keep agents out of every screen.
        "observedBundleIds": seen_bundles,
        "locked": locked,
        "incomingCallDetected": incoming_call,
        "topBannerDetected": top_banner,
        "lockStateSource": effective_source,
        "lockStateUnavailable": effective_unavailable,
    }


class CoreDeviceTransportAdapter:
    """Lazy pymobiledevice3 v11.69.1 CoreDevice/RSD transport adapter (no root).

    Supports both USB (`CoreDeviceProxy` / `pmd-pytcp`) and LAN Wi-Fi
    (`RemotePairingTunnelService` via explicit `wifi_host`, never requiring a
    local Wi-Fi NIC so Ethernet-connected LAN hosts work seamlessly).
    """

    # Two-part keep-awake (agent-iphone backend.renew_keep_awake / send_idle_reset_heartbeat):
    # RSD power assertions keep the CPU/tunnel up; an IndigoHID Consumer-Control "Unassigned"
    # pulse resets SpringBoard's GlobalBacklightIdleTimer without opening DisplayService
    # (Camera/Face ID stay usable) or attaching a virtual keyboard (software keyboard stays).
    KEEP_AWAKE_ASSERTION_TYPES = ("AMDPowerAssertionTypeWirelessSync", "PreventUserIdleSystemSleep")
    KEEP_AWAKE_ASSERTION_TIMEOUT_SECS = 300.0
    KEEP_AWAKE_RENEW_SECS = 120.0
    KEEP_AWAKE_HEARTBEAT_SECS = 12.0
    KEEP_AWAKE_PULSE_SECS = 0.015
    INDIGO_KEEP_AWAKE_USAGE_PAGE = 0x0C
    INDIGO_KEEP_AWAKE_USAGE_CODE = 0x00
    LOCKSTATE_TIMEOUT_SECS = 2.5
    FOREGROUND_AX_TIMEOUT_SECS = 3.5
    SCREENSHOT_TIMEOUT_SECS = 5.0
    AX_TOTAL_BUDGET_SECS = 7.5
    AX_VISUAL_BUDGET_SECS = 4.5
    AX_VISUAL_BUDGET_ITEMS = 12
    AX_VISUAL_SHOT_TIMEOUT_SECS = 1.5
    AX_ITEM_TIMEOUT_SECS = 1.5
    TAILNET_CONNECT_TIMEOUT_SECS = 8.0

    def __init__(self):
        self._tunnels = {}
        self._rsds = {}
        self._rsd_hosts = {}
        self._display_svcs = {}
        self._display_locks = {}
        self._stream_owner_locks = {}
        self._active_streams = {}
        self._cached_keyframes = {}
        self._cached_keyframes_bytes = 0
        self._device_locked = {}
        self._clock = time.monotonic
        self._stream_gen = 0
        self._rtcp_rr_interval_secs = 1.0
        self._stream_recv_poll_secs = 0.5
        self._hid_svcs = {}
        self._kbd_svcs = {}
        self._screen_capture_svcs = {}
        self._wifi_hosts = {}
        self._tailnet_hosts = {}
        self._pairing_ports = {}
        self._pair_lock = asyncio.Lock()
        self._keep_awake = {}
        self._background_tasks = set()
        self._block_sensitive_apps = (
            os.environ.get("GOAT_PHYSICAL_IOS_BLOCK_SENSITIVE_APPS", "").strip().lower()
            in ("1", "true", "yes")
        )

    def set_block_sensitive_apps(self, enabled):
        self._block_sensitive_apps = bool(enabled)
        return self._block_sensitive_apps

    def set_wifi_host(self, udid, wifi_host):
        udid = validate_udid(udid)
        validated = validate_lan_wifi_host(wifi_host)
        if udid in self._wifi_hosts:
            del self._wifi_hosts[udid]
        elif len(self._wifi_hosts) >= 256:
            self._wifi_hosts.pop(next(iter(self._wifi_hosts)), None)
        self._wifi_hosts[udid] = validated
        self._tailnet_hosts.pop(udid, None)
        return validated

    def set_tailnet_host(self, udid, host, port):
        """Uses the tailnet address the host process verified for this device."""
        udid = validate_udid(udid)
        target = (validate_tailnet_host(host), validate_port(port))
        if udid not in self._tailnet_hosts and len(self._tailnet_hosts) >= 256:
            self._tailnet_hosts.pop(next(iter(self._tailnet_hosts)))
        self._wifi_hosts.pop(udid, None)
        self._tailnet_hosts[udid] = target

    def forget_tailnet_host(self, udid):
        return self._tailnet_hosts.pop(validate_udid(udid), None) is not None

    def wifi_host_for(self, udid):
        udid = validate_udid(udid)
        tailnet = self._tailnet_hosts.get(udid)
        return tailnet[0] if tailnet is not None else self._wifi_hosts.get(udid)

    def _require_pmd3(self):
        if "pymobiledevice3" in sys.modules:
            return
        if importlib.util.find_spec("pymobiledevice3") is None:
            raise BridgeError(
                503,
                "sidecar_unavailable",
                "pymobiledevice3 is not installed in this environment",
            )

    _RE_9022_CODE = re.compile(r"(?<![\d.])9022(?!\d)")
    _RE_9022_PORT = re.compile(
        r"(?:\bport\s*[:=]?\s*|(?:localhost|\b\d{1,3}(?:\.\d{1,3}){3}|\])\s*:)9022\b",
        re.IGNORECASE,
    )
    _RE_9022_DOMAIN = re.compile(
        r"mediaStreamSensorInUse|mediaStreamInterruptedBySensorActivity|notSessionOwner",
        re.IGNORECASE,
    )

    def _set_device_locked(self, udid, locked):
        is_locked = bool(locked)
        self._device_locked[udid] = is_locked
        if is_locked:
            self._evict_cached_keyframe(udid)

    def _evict_cached_keyframe(self, udid):
        old = self._cached_keyframes.pop(udid, None)
        if old is not None:
            self._cached_keyframes_bytes = max(
                0, self._cached_keyframes_bytes - int(old.get("byte_size", 0))
            )

    def _store_cached_keyframe(self, udid, param_sets, nals, ts_us, param_revision):
        if self._device_locked.get(udid):
            self._evict_cached_keyframe(udid)
            return
        ps_copy = {k: param_sets[k] for k in (32, 33, 34)}
        nals_copy = list(nals)
        byte_size = sum(len(v) for v in ps_copy.values()) + sum(len(n) for n in nals_copy)
        if byte_size > KEYFRAME_CACHE_MAX_BYTES:
            self._evict_cached_keyframe(udid)
            return
        self._evict_cached_keyframe(udid)
        self._cached_keyframes[udid] = {
            "param_sets": ps_copy,
            "nals": nals_copy,
            "ts_us": ts_us,
            "param_revision": param_revision,
            "cached_at": self._clock(),
            "byte_size": byte_size,
        }
        self._cached_keyframes_bytes += byte_size
        while (
            len(self._cached_keyframes) > KEYFRAME_CACHE_MAX_ENTRIES
            or self._cached_keyframes_bytes > KEYFRAME_CACHE_MAX_BYTES
        ):
            oldest_udid = next(iter(self._cached_keyframes))
            self._evict_cached_keyframe(oldest_udid)

    def _get_cached_keyframe(self, udid):
        if self._device_locked.get(udid):
            self._evict_cached_keyframe(udid)
            return None
        entry = self._cached_keyframes.get(udid)
        if entry is None:
            return None
        if (self._clock() - float(entry.get("cached_at", 0.0))) > KEYFRAME_CACHE_TTL_SECS:
            self._evict_cached_keyframe(udid)
            return None
        return entry

    def _is_9022_error(self, exc):
        seen = set()
        cur = exc
        while cur is not None and id(cur) not in seen:
            seen.add(id(cur))
            msg = str(cur)
            if self._RE_9022_DOMAIN.search(msg):
                return True
            if self._RE_9022_CODE.search(msg) and not self._RE_9022_PORT.search(msg):
                return True
            try:
                from pymobiledevice3.remote.core_device.display_service import is_media_in_use_error
                if is_media_in_use_error(cur) and not self._RE_9022_PORT.search(msg) and (
                    self._RE_9022_CODE.search(msg) or self._RE_9022_DOMAIN.search(msg) or "9022" not in msg
                ):
                    return True
            except ImportError:
                pass
            cur = cur.__cause__ or cur.__context__
        return False

    async def _ensure_rsd(self, udid, wifi_host=None, tailnet=None):
        """Cached RSD per UDID. A cached RSD is only trusted until a call over it fails with a
        transport error: `invalidate_rsd` then drops it so the next call reconnects."""
        self._require_pmd3()
        if tailnet is None and wifi_host is None:
            tailnet = self._tailnet_hosts.get(udid)
        if tailnet is not None:
            effective_host = validate_tailnet_host(tailnet[0])
        else:
            effective_host = wifi_host if wifi_host is not None else self._wifi_hosts.get(udid)
            if effective_host is not None:
                validate_lan_wifi_host(effective_host)
        if udid in self._rsds:
            if self._rsd_hosts.get(udid) == effective_host:
                return self._rsds[udid]
            # Configured transport/wifi_host changed -> close stale tunnel and reconnect on new host!
            await self.close_tunnel(udid)
        try:
            from pymobiledevice3.lockdown import create_using_usbmux
            from pymobiledevice3.remote.remote_service_discovery import RemoteServiceDiscoveryService
            from pymobiledevice3.remote import tunnel_service as ts_mod
            from pymobiledevice3.remote.tunnel_service import (
                CoreDeviceTunnelProxy,
                create_core_device_tunnel_service_using_remotepairing,
            )
        except ImportError as exc:
            raise BridgeError(503, "sidecar_unavailable", "pymobiledevice3 CoreDevice modules unavailable") from exc

        try:
            from pymobiledevice3.remote.rsd_tunnel import PreferredRsdTunnel
        except ImportError:
            PreferredRsdTunnel = None
        try:
            from pymobiledevice3.remote.userspace_tunnel import TunnelProvider, UserspaceRsdTunnel
        except ImportError:
            TunnelProvider = None
            UserspaceRsdTunnel = None

        async def _resolve_remotepairing_service():
            if tailnet is not None:
                # Discovery does not cross a tailnet, so the port is the one seen on the LAN.
                return await _maybe_await(create_core_device_tunnel_service_using_remotepairing(
                    udid, effective_host, tailnet[1], autopair=False,
                    connect_timeout=self.TAILNET_CONNECT_TIMEOUT_SECS))
            params = inspect.signature(create_core_device_tunnel_service_using_remotepairing).parameters
            if "port" in params:
                # Discovery verifies existing pair records for this device. Never
                # fall back to creating a record if no paired address matches.
                getter = getattr(ts_mod, "get_remote_pairing_tunnel_services", None)
                if getter is None:
                    raise RuntimeError("get_remote_pairing_tunnel_services unavailable")
                candidates = await _maybe_aiter(getter(udid=udid))
                matched = None
                for cand in candidates:
                    self._note_pairing_port(udid, cand)
                    if matched is None and getattr(cand, "hostname", None) == effective_host:
                        matched = cand
                    else:
                        await _close_if_present(cand)
                if matched is None:
                    raise BridgeError(502, "wifi_unavailable", _LAN_DIAGNOSTIC)
                return matched
            return await _maybe_await(
                create_core_device_tunnel_service_using_remotepairing(effective_host, udid=udid, autopair=False)
            )

        # Prefer rootless userspace RSD tunnels (pmd-pytcp) over kernel utun on both USB and Wi-Fi.
        if effective_host is None and PreferredRsdTunnel is not None:
            handle = PreferredRsdTunnel(serial=udid, autopair=False)
            try:
                rsd = await _maybe_await(handle.aopen())
            except Exception as exc:
                await _close_if_present(handle)
                _raise_if_trust_error(exc)
                raise
            self._tunnels[udid] = ("preferred", handle, None)
            self._rsds[udid] = rsd
            self._rsd_hosts[udid] = None
            return rsd

        if effective_host is not None and UserspaceRsdTunnel is not None and TunnelProvider is not None:
            ts_mod.USE_USERSPACE_TUNNEL = True
            async def _wifi_provider_factory():
                tunnel_svc = await _resolve_remotepairing_service()
                return TunnelProvider(tunnel_svc)

            handle = UserspaceRsdTunnel(
                serial=udid,
                autopair=False,
                provider_factory=_wifi_provider_factory,
            )
            try:
                rsd = await _maybe_await(handle.aopen())
            except Exception as exc:
                await _close_if_present(handle)
                _raise_if_trust_error(exc)
                raise BridgeError(502, "wifi_unavailable", _LAN_DIAGNOSTIC) from exc
            if tailnet is not None and str(getattr(rsd, "udid", None) or "").upper() != udid:
                # Pair-verify is one-way: only the tunnel itself names the device behind it.
                await _close_if_present(handle)
                raise BridgeError(502, "wifi_unavailable", "Another device answered at this address")
            self._tunnels[udid] = ("preferred", handle, None)
            self._rsds[udid] = rsd
            self._rsd_hosts[udid] = effective_host
            return rsd

        if tailnet is not None:
            raise BridgeError(503, "sidecar_unavailable", "Tailnet tunnels unavailable")

        # Legacy/mock fallback when PreferredRsdTunnel / UserspaceRsdTunnel are not available.
        tunnel_ctx = None
        tunnel = None
        owner = None
        try:
            if effective_host is not None:
                ts_mod.USE_USERSPACE_TUNNEL = True
                tunnel_svc = await _resolve_remotepairing_service()
                owner = tunnel_svc
                if hasattr(tunnel_svc, "start_tcp_tunnel"):
                    tunnel_ctx = tunnel_svc.start_tcp_tunnel()
                elif hasattr(tunnel_svc, "start_quic_tunnel"):
                    tunnel_ctx = tunnel_svc.start_quic_tunnel()
                elif hasattr(tunnel_svc, "start_tunnel"):
                    tunnel_ctx = tunnel_svc.start_tunnel()
                else:
                    tunnel_ctx = ts_mod.start_tunnel(tunnel_svc)
            else:
                lockdown = await _create_usbmux_lockdown(create_using_usbmux, serial=udid)
                owner = lockdown
                if hasattr(CoreDeviceTunnelProxy, "create"):
                    proxy = await _maybe_await(CoreDeviceTunnelProxy.create(lockdown))
                else:
                    proxy = CoreDeviceTunnelProxy(lockdown)
                if hasattr(proxy, "start_tcp_tunnel"):
                    tunnel_ctx = proxy.start_tcp_tunnel()
                elif hasattr(proxy, "start_tunnel"):
                    tunnel_ctx = proxy.start_tunnel()
                else:
                    tunnel_ctx = ts_mod.start_tunnel(proxy)
            tunnel = await tunnel_ctx.__aenter__()
            rsd = RemoteServiceDiscoveryService((tunnel.address, tunnel.port))
            await _maybe_await(rsd.connect())
        except Exception as exc:
            if tunnel is not None and tunnel_ctx is not None:
                try:
                    await tunnel_ctx.__aexit__(None, None, None)
                except Exception:
                    pass
            await _close_if_present(owner)
            if isinstance(exc, BridgeError):
                raise
            _raise_if_trust_error(exc)
            if effective_host is not None:
                raise BridgeError(502, "wifi_unavailable", _LAN_DIAGNOSTIC) from exc
            raise
        self._tunnels[udid] = (tunnel_ctx, tunnel, owner)
        self._rsds[udid] = rsd
        self._rsd_hosts[udid] = effective_host
        return rsd

    def _note_pairing_port(self, udid, service):
        with contextlib.suppress(ValueError):
            port = validate_port(getattr(service, "port", None))
            if udid not in self._pairing_ports and len(self._pairing_ports) >= 256:
                self._pairing_ports.pop(next(iter(self._pairing_ports)))
            self._pairing_ports[udid] = port

    async def _find_pairing_port(self, udid):
        """The port this device answers pairing on, from its own announcement on the LAN."""
        from pymobiledevice3.remote import tunnel_service as ts_mod
        for service in await _maybe_aiter(ts_mod.get_remote_pairing_tunnel_services(udid=udid)):
            self._note_pairing_port(udid, service)
            await _close_if_present(service)
        port = self._pairing_ports.get(udid)
        if port is None:
            raise BridgeError(502, "wifi_unavailable",
                              "Connect the device and this computer to the same network once, then "
                              "add its tailnet address.")
        return port

    async def open_tailnet(self, udid, host):
        """Opens a tunnel to a tailnet address and keeps the address only when this device answers."""
        udid = validate_udid(udid)
        host = validate_tailnet_host(host)
        port = await self._find_pairing_port(udid)
        await self.close_tunnel(udid)
        await self._ensure_rsd(udid, tailnet=(host, port))
        self.set_tailnet_host(udid, host, port)
        return port

    async def list_devices(self):
        self._require_pmd3()
        try:
            from pymobiledevice3.usbmux import list_devices as usbmux_list_devices
            from pymobiledevice3.lockdown import create_using_usbmux
            mux_devices = await _maybe_aiter(usbmux_list_devices())
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to list physical iOS devices") from exc
        devices = []
        for mux in mux_devices:
            serial = getattr(mux, "serial", "")
            try:
                udid = validate_udid(serial)
            except ValueError:
                continue
            vals = {}
            pairing_required = False
            ld = None
            try:
                ld = await _create_usbmux_lockdown(create_using_usbmux, serial=serial, autopair=False)
                raw_vals = getattr(ld, "all_values", None)
                if isinstance(raw_vals, dict) and raw_vals:
                    vals = raw_vals
                elif hasattr(ld, "get_value"):
                    fetched = await _maybe_await(ld.get_value())
                    vals = fetched if isinstance(fetched, dict) else {}
            except BridgeError as exc:
                # Keep other attached devices discoverable. The stream request
                # for this device must report a trust issue before checking its OS.
                if exc.code != "pairing_required":
                    raise
                pairing_required = True
            except Exception:
                vals = {}
            finally:
                await _close_if_present(ld)
            product_type = str(vals.get("ProductType") or "iPhone")
            device_class = "ipad" if product_type.startswith("iPad") else "iphone"
            scale = 2.0 if device_class == "ipad" else 3.0
            locked = await self._cached_lockstate(udid)
            devices.append({
                "udid": udid,
                "name": str(vals.get("DeviceName") or udid),
                "productType": product_type,
                "deviceClass": device_class,
                "iosVersion": str(vals.get("ProductVersion") or ""),
                "pairingRequired": pairing_required,
                "transport": "wifi" if getattr(mux, "is_network", False) else "usb",
                "pairedWifi": bool(vals.get("EnableWifiDebugging") or vals.get("EnableWifiConnections", False)),
                "locked": locked,
                "paused": False,
                "allowControl": False,
                "orientation": "portrait",
                "scaleFactor": scale,
                "scaleFactorEstimated": True,
            })
        return devices

    async def _cached_lockstate(self, udid):
        """Authoritative lock state over an RSD that is already open, else None (unknown).
        Discovery never opens a tunnel just to read the lock."""
        rsd = self._rsds.get(udid)
        if rsd is None:
            return None
        try:
            from pymobiledevice3.remote.core_device.device_info import DeviceInfoService

            async def _query():
                async with _use_service(DeviceInfoService(rsd)) as info_svc:
                    return await _maybe_await(info_svc.get_lockstate())

            locked = parse_lockstate_optional(await asyncio.wait_for(_query(), timeout=2.0))
            if locked is not None:
                self._set_device_locked(udid, locked)
            return locked
        except Exception:
            return None

    async def invalidate_rsd(self, udid):
        """Drop a cached RSD (and everything opened over it) after a transport failure."""
        if udid in self._rsds or udid in self._tunnels or udid in self._keep_awake:
            await self.close_tunnel(udid)

    def _spawn_background(self, coro):
        task = asyncio.ensure_future(coro)
        self._background_tasks.add(task)
        task.add_done_callback(self._background_tasks.discard)
        return task

    async def _renew_power_assertions(self, udid, rsd):
        """Take both power assertions on a fresh exit stack and swap it in only when at least
        one is held, so a renewal never leaves a gap and a failed one keeps the old stack."""
        try:
            from pymobiledevice3.services.power_assertion import PowerAssertionService
        except ImportError:
            return False
        new_stack = contextlib.AsyncExitStack()
        held = 0
        for assertion_type in self.KEEP_AWAKE_ASSERTION_TYPES:
            try:
                svc = await new_stack.enter_async_context(PowerAssertionService(rsd))
                await new_stack.enter_async_context(
                    svc.create_power_assertion(
                        assertion_type,
                        "goat.keep-awake",
                        self.KEEP_AWAKE_ASSERTION_TIMEOUT_SECS,
                        "Keep the iPhone awake while GOAT shows or drives it",
                    )
                )
                held += 1
            except Exception as exc:
                if looks_like_transport_failure(exc):
                    with contextlib.suppress(BaseException):
                        await new_stack.aclose()
                    raise
        state = self._keep_awake.get(udid)
        if held == 0 or state is None:
            with contextlib.suppress(BaseException):
                await new_stack.aclose()
            return False
        old_stack = state.get("stack")
        state["stack"] = new_stack
        if old_stack is not None:
            with contextlib.suppress(BaseException):
                await old_stack.aclose()
        return True

    async def _close_keep_awake_hid(self, state):
        hid = state.pop("hid", None)
        if hid is None:
            return
        with contextlib.suppress(BaseException):
            if hasattr(hid, "__aexit__"):
                await asyncio.wait_for(hid.__aexit__(None, None, None), timeout=3)
            else:
                await asyncio.wait_for(_close_if_present(hid), timeout=3)

    async def _send_idle_reset_heartbeat(self, udid, rsd):
        """One IndigoHID Consumer-Control Unassigned press (0x0C/0x00, down, 15 ms, up) on a
        keep-awake-owned HID session, so releasing input HID never ends the heartbeat."""
        state = self._keep_awake.get(udid)
        if state is None:
            return False
        try:
            from pymobiledevice3.remote.core_device import hid_service as hs
        except ImportError:
            return False
        indigo_cls = getattr(hs, "IndigoHIDService", None)
        if indigo_cls is None:
            return False
        down = getattr(hs, "HID_BUTTON_STATE_DOWN", 1)
        up = getattr(hs, "HID_BUTTON_STATE_UP", 0)
        try:
            hid = state.get("hid")
            if hid is None:
                hid = indigo_cls(rsd)
                if hasattr(hid, "__aenter__"):
                    await hid.__aenter__()
                elif hasattr(hid, "connect"):
                    await _maybe_await(hid.connect())
                state["hid"] = hid
            await hid.send_button(self.INDIGO_KEEP_AWAKE_USAGE_PAGE, self.INDIGO_KEEP_AWAKE_USAGE_CODE, down)
            await asyncio.sleep(self.KEEP_AWAKE_PULSE_SECS)
            await hid.send_button(self.INDIGO_KEEP_AWAKE_USAGE_PAGE, self.INDIGO_KEEP_AWAKE_USAGE_CODE, up)
            return True
        except Exception as exc:
            await self._close_keep_awake_hid(state)
            if looks_like_transport_failure(exc):
                raise
            return False

    def keep_awake_status(self, udid):
        state = self._keep_awake.get(udid)
        task = state.get("task") if state else None
        active = bool(state) and task is not None and not task.done()
        return {
            "ok": True,
            "active": active,
            "powerAssertion": bool(active and state.get("power")),
            "heartbeat": bool(active and state.get("heartbeat")),
        }

    async def start_keep_awake(self, udid):
        """Start (or confirm) keep-awake: first renewal and heartbeat run now, then a loop
        renews the assertions every KEEP_AWAKE_RENEW_SECS and pulses every
        KEEP_AWAKE_HEARTBEAT_SECS until stop_keep_awake, close_tunnel or a transport drop."""
        if self.keep_awake_status(udid)["active"]:
            return self.keep_awake_status(udid)
        await self.stop_keep_awake(udid)
        rsd = await self._ensure_rsd(udid)
        now = asyncio.get_running_loop().time()
        state = {
            "stop": asyncio.Event(), "stack": None, "hid": None, "task": None,
            "renewed_at": now, "heartbeat_at": now, "renewals": 0, "heartbeats": 0,
            "power": False, "heartbeat": False,
        }
        self._keep_awake[udid] = state
        try:
            state["power"] = await self._renew_power_assertions(udid, rsd)
            state["heartbeat"] = await self._send_idle_reset_heartbeat(udid, rsd)
        except Exception as exc:
            await self.stop_keep_awake(udid)
            if looks_like_transport_failure(exc):
                await self.invalidate_rsd(udid)
            raise BridgeError(502, "upstream_error", "Failed to start keep-awake") from exc
        if not (state["power"] or state["heartbeat"]):
            await self.stop_keep_awake(udid)
            return self.keep_awake_status(udid)
        state["renewals"] = int(state["power"])
        state["heartbeats"] = int(state["heartbeat"])
        state["task"] = asyncio.create_task(self._keep_awake_loop(udid, state))
        return self.keep_awake_status(udid)

    async def _keep_awake_loop(self, udid, state):
        loop = asyncio.get_running_loop()
        stop = state["stop"]
        try:
            while not stop.is_set():
                next_due = min(
                    state["renewed_at"] + self.KEEP_AWAKE_RENEW_SECS,
                    state["heartbeat_at"] + self.KEEP_AWAKE_HEARTBEAT_SECS,
                )
                with contextlib.suppress(asyncio.TimeoutError):
                    await asyncio.wait_for(stop.wait(), timeout=max(0.0, next_due - loop.time()))
                if stop.is_set():
                    return
                rsd = self._rsds.get(udid)
                if rsd is None:
                    return
                now = loop.time()
                if now - state["renewed_at"] >= self.KEEP_AWAKE_RENEW_SECS:
                    state["renewed_at"] = now
                    if await self._renew_power_assertions(udid, rsd):
                        state["renewals"] += 1
                if now - state["heartbeat_at"] >= self.KEEP_AWAKE_HEARTBEAT_SECS:
                    state["heartbeat_at"] = now
                    if await self._send_idle_reset_heartbeat(udid, rsd):
                        state["heartbeats"] += 1
        except asyncio.CancelledError:
            raise
        except Exception as exc:
            # The tunnel under the cached RSD is gone: release what we hold, forget the entry,
            # and invalidate the RSD from outside this task (close_tunnel awaits this task).
            if self._keep_awake.get(udid) is state:
                self._keep_awake.pop(udid, None)
            await self._release_keep_awake(state)
            if looks_like_transport_failure(exc):
                self._spawn_background(self.invalidate_rsd(udid))

    async def _release_keep_awake(self, state):
        await self._close_keep_awake_hid(state)
        stack = state.pop("stack", None)
        if stack is not None:
            with contextlib.suppress(BaseException):
                await asyncio.wait_for(stack.aclose(), timeout=3)

    async def stop_keep_awake(self, udid):
        """Stop the loop and release the power assertions and heartbeat HID session."""
        state = self._keep_awake.pop(udid, None)
        if state is None:
            return self.keep_awake_status(udid)
        state["stop"].set()
        task = state.get("task")
        if task is not None and not task.done() and task is not asyncio.current_task():
            task.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await task
        await self._release_keep_awake(state)
        return self.keep_awake_status(udid)

    async def _close_screen_capture_service(self, udid):
        cached = self._screen_capture_svcs.pop(udid, None)
        if cached is None:
            return
        session, _svc = cached
        with contextlib.suppress(asyncio.TimeoutError, Exception):
            await asyncio.wait_for(session.__aexit__(None, None, None), timeout=3.0)

    async def foreground_state(self, udid):
        """Authoritative foreground, lock, and incoming-call inspection with iOS 27.3 AX fallback.

        Queries CoreDevice `DeviceInfoService(rsd).get_lockstate()` first (works
        over both Wi-Fi and USB), falling back to Lockdown `LockState` /
        `DeviceIsLocked` (never `PasswordProtected`), and scans all accessibility
        elements via `classify_foreground_snapshot`.
        """
        rsd = await self._ensure_rsd(udid)
        try:
            from pymobiledevice3.services.accessibilityaudit import AccessibilityAudit

            lock_state = None
            lock_state_source = None
            coredevice_lockstate_unsupported = False
            try:
                from pymobiledevice3.remote.core_device.device_info import DeviceInfoService

                async def _query_coredevice():
                    async with _use_service(DeviceInfoService(rsd)) as info_svc:
                        return await _maybe_await(info_svc.get_lockstate())

                raw_cd = await asyncio.wait_for(_query_coredevice(), timeout=self.LOCKSTATE_TIMEOUT_SECS)
                if parse_lockstate_optional(raw_cd) is not None:
                    lock_state = raw_cd
                    lock_state_source = "coredevice"
            except Exception as exc:
                if looks_like_transport_failure(exc):
                    raise
                if _is_lockstate_unimplemented_error(exc):
                    coredevice_lockstate_unsupported = True

            lockdown_lockstate_missing = False
            if lock_state is None:
                ld = None
                try:
                    from pymobiledevice3.lockdown import create_using_usbmux
                    ld = await _create_usbmux_lockdown(create_using_usbmux, serial=udid, autopair=False)
                    missing_keys = 0
                    for key in ("LockState", "DeviceIsLocked"):
                        try:
                            val = await _maybe_await(ld.get_value(key=key))
                        except Exception as key_exc:
                            if _is_lockdown_value_missing_error(key_exc):
                                missing_keys += 1
                                continue
                            _raise_if_trust_error(key_exc)
                            break
                        if val is None:
                            missing_keys += 1
                            continue
                        if parse_lockstate_optional(val) is not None:
                            lock_state = val
                            lock_state_source = "lockdown"
                            break
                    if lock_state is None and missing_keys == 2:
                        lockdown_lockstate_missing = True
                except BridgeError:
                    raise
                except Exception:
                    # On Wi-Fi-only sessions usbmux may be absent; allow AX fallback only if
                    # CoreDevice explicitly reported get_lockstate() unimplemented.
                    if coredevice_lockstate_unsupported and self.wifi_host_for(udid):
                        lockdown_lockstate_missing = True
                finally:
                    await _close_if_present(ld)

            lock_state_unavailable = bool(
                lock_state is None
                and coredevice_lockstate_unsupported
                and lockdown_lockstate_missing
            )

            async with _use_service(AccessibilityAudit(rsd)) as audit:
                elements = [
                    elem
                    async for elem in _iter_audit_elements_bounded(
                        audit,
                        item_timeout=self.AX_ITEM_TIMEOUT_SECS,
                        total_timeout=self.FOREGROUND_AX_TIMEOUT_SECS,
                    )
                ]
            return classify_foreground_snapshot(
                lock_state,
                elements,
                lock_state_unavailable=lock_state_unavailable,
                lock_state_source=lock_state_source,
            )
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to query foreground state") from exc

    async def screenshot_png(self, udid):
        rsd = await self._ensure_rsd(udid)
        try:
            try:
                from pymobiledevice3.remote.core_device.screen_capture_service import ScreenCaptureService
            except ImportError:
                ScreenCaptureService = None

            if ScreenCaptureService is not None:
                cached = self._screen_capture_svcs.get(udid)
                if cached is not None:
                    _session, svc = cached
                    try:
                        res = await asyncio.wait_for(
                            _maybe_await(svc.capture_screenshot(requested_format="png")),
                            timeout=self.SCREENSHOT_TIMEOUT_SECS,
                        )
                        raw_img = res["image"] if isinstance(res, dict) and "image" in res else res
                        return bytes(raw_img)
                    except asyncio.CancelledError:
                        await self._close_screen_capture_service(udid)
                        raise
                    except Exception as exc:
                        await self._close_screen_capture_service(udid)
                        if looks_like_transport_failure(exc):
                            raise

                session = _use_service(ScreenCaptureService(rsd))
                svc = await session.__aenter__()
                self._screen_capture_svcs[udid] = (session, svc)
                try:
                    res = await asyncio.wait_for(
                        _maybe_await(svc.capture_screenshot(requested_format="png")),
                        timeout=self.SCREENSHOT_TIMEOUT_SECS,
                    )
                    raw_img = res["image"] if isinstance(res, dict) and "image" in res else res
                    return bytes(raw_img)
                except BaseException:
                    await self._close_screen_capture_service(udid)
                    raise

            from pymobiledevice3.services.screenshot import ScreenshotService
            async with _use_service(ScreenshotService(rsd)) as svc:
                return bytes(
                    await asyncio.wait_for(
                        _maybe_await(svc.take_screenshot()),
                        timeout=self.SCREENSHOT_TIMEOUT_SECS,
                    )
                )
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to capture screenshot") from exc

    async def ax_elements(self, udid, ax_include_frames=False, before_png=None):
        rsd = await self._ensure_rsd(udid)
        loop = asyncio.get_running_loop()
        started = loop.time()
        total_deadline = started + max(0.05, float(self.AX_TOTAL_BUDGET_SECS))
        visual_deadline = started + max(0.05, float(self.AX_VISUAL_BUDGET_SECS))
        if ax_include_frames and before_png is None:
            rem = min(visual_deadline, total_deadline) - loop.time()
            if rem > 0.02:
                try:
                    before_png = await asyncio.wait_for(
                        self.screenshot_png(udid),
                        timeout=min(self.AX_VISUAL_SHOT_TIMEOUT_SECS, rem),
                    )
                except Exception:
                    before_png = None
        try:
            from pymobiledevice3.services.accessibilityaudit import AccessibilityAudit
            async with _use_service(AccessibilityAudit(rsd)) as audit:
                async def _collect():
                    out = []
                    visual_budget = max(0, int(self.AX_VISUAL_BUDGET_ITEMS))
                    remaining_total = max(0.05, total_deadline - loop.time())
                    async for elem in _iter_audit_elements_bounded(
                        audit,
                        item_timeout=self.AX_ITEM_TIMEOUT_SECS,
                        total_timeout=remaining_total,
                    ):
                        native_bbox = _extract_native_ax_bbox(elem)
                        if native_bbox is None and ax_include_frames and before_png and visual_budget > 0:
                            rem_visual = min(visual_deadline, total_deadline) - loop.time()
                            if rem_visual > 0.02:
                                visual_budget -= 1
                                try:
                                    after_png = await asyncio.wait_for(
                                        self.screenshot_png(udid),
                                        timeout=min(self.AX_VISUAL_SHOT_TIMEOUT_SECS, rem_visual),
                                    )
                                    native_bbox = extract_ax_highlight_bbox(before_png, after_png)
                                except Exception:
                                    native_bbox = None
                            else:
                                visual_budget = 0
                        bbox = native_bbox or {"x": 0.0, "y": 0.0, "width": 0.0, "height": 0.0}
                        if isinstance(elem, dict):
                            entry = dict(elem)
                            entry["bbox"] = bbox
                            out.append(entry)
                        else:
                            label = (
                                getattr(elem, "label", None)
                                or getattr(elem, "caption", None)
                                or getattr(elem, "spoken_description", None)
                                or ""
                            )
                            out.append({
                                "label": str(label),
                                "text": getattr(elem, "value", None),
                                "role": str(getattr(elem, "type", "element")),
                                "bbox": bbox,
                            })
                    return out

                return await capture_ax_with_visuals(audit, _collect, ax_include_frames=ax_include_frames)
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to query accessibility elements") from exc

    async def ax_press(self, udid, label=None, index=None, orientation="rot0", revocation_check=None):
        """Activate a matched accessibility element directly via AccessibilityAudit."""
        label_norm = str(label).strip().lower() if label is not None else ""
        if index is None and not label_norm:
            raise BridgeError(400, "invalid_input", "ax_press requires label or index")
        if index is not None:
            try:
                index = int(index)
            except (TypeError, ValueError) as exc:
                raise BridgeError(400, "invalid_input", "Invalid accessibility index") from exc
            if index < 0:
                raise BridgeError(400, "invalid_input", "Negative accessibility index")
        rsd = await self._ensure_rsd(udid)
        if revocation_check is not None:
            revocation_check()
        try:
            from pymobiledevice3.services.accessibilityaudit import AccessibilityAudit
            async with _use_service(AccessibilityAudit(rsd)) as audit:
                elements = [
                    elem
                    async for elem in _iter_audit_elements_bounded(
                        audit,
                        item_timeout=self.AX_ITEM_TIMEOUT_SECS,
                        total_timeout=self.AX_TOTAL_BUDGET_SECS,
                    )
                ]
                target = None
                for idx, elem in enumerate(elements):
                    if index is not None and idx == index:
                        target = elem
                        break
                    if label_norm:
                        if isinstance(elem, dict):
                            cand = str(elem.get("label") or elem.get("caption") or elem.get("text") or "").strip().lower()
                        else:
                            cand = str(
                                getattr(elem, "label", None)
                                or getattr(elem, "caption", None)
                                or getattr(elem, "spoken_description", None)
                                or ""
                            ).strip().lower()
                        if cand == label_norm:
                            target = elem
                            break
                if target is None:
                    raise BridgeError(404, "not_found", "Accessibility element not found")
                if revocation_check is not None:
                    revocation_check()
                raw_elem = getattr(target, "element", target)
                if hasattr(audit, "perform_press"):
                    await _maybe_await(audit.perform_press(raw_elem))
                    return
                if hasattr(audit, "perform_action"):
                    await _maybe_await(audit.perform_action(raw_elem, "press"))
                    return
                if hasattr(audit, "tap_element"):
                    await _maybe_await(audit.tap_element(raw_elem))
                    return
                if hasattr(target, "press") and callable(target.press):
                    await _maybe_await(target.press())
                    return
                if hasattr(target, "activate") and callable(target.activate):
                    await _maybe_await(target.activate())
                    return
                fallback_bbox = _extract_native_ax_bbox(target)
                if fallback_bbox is not None:
                    cx = fallback_bbox["x"] + fallback_bbox["width"] / 2.0
                    cy = fallback_bbox["y"] + fallback_bbox["height"] / 2.0
                    await self.send_input(
                        udid,
                        {"type": "tap", "x": cx, "y": cy},
                        orientation=orientation,
                        revocation_check=revocation_check,
                    )
                    return
                raise BridgeError(502, "upstream_error", "Accessibility press not supported by transport")
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to press accessibility element") from exc

    async def list_apps(self, udid):
        self._require_pmd3()
        try:
            try:
                from pymobiledevice3.remote.core_device.app_service import AppServiceService
            except ImportError:
                AppServiceService = None

            if AppServiceService is not None and hasattr(AppServiceService, "list_apps"):
                rsd = await self._ensure_rsd(udid)
                async with _use_service(AppServiceService(rsd)) as svc:
                    raw_apps = await _maybe_await(svc.list_apps())
                apps = []
                if isinstance(raw_apps, dict):
                    iterable = [
                        {**(meta if isinstance(meta, dict) else {}), "bundleIdentifier": bid}
                        for bid, meta in raw_apps.items()
                    ]
                else:
                    iterable = list(raw_apps or ())
                for item in iterable:
                    if not isinstance(item, dict):
                        continue
                    bid = str(
                        item.get("bundleIdentifier")
                        or item.get("CFBundleIdentifier")
                        or item.get("bundleId")
                        or ""
                    )
                    if not bid:
                        continue
                    apps.append({
                        "bundleId": bid,
                        "name": str(
                            item.get("name")
                            or item.get("CFBundleDisplayName")
                            or item.get("CFBundleName")
                            or bid
                        ),
                        "version": (
                            item.get("bundleVersion")
                            or item.get("version")
                            or item.get("CFBundleShortVersionString")
                        ),
                        "blocked": bool(self._block_sensitive_apps and is_bundle_blocked(bid)),
                    })
                return apps

            ld = None
            try:
                from pymobiledevice3.lockdown import create_using_usbmux
                from pymobiledevice3.services.installation_proxy import InstallationProxyService
                ld = await _create_usbmux_lockdown(create_using_usbmux, serial=udid)
                async with _use_service(InstallationProxyService(ld)) as svc:
                    raw = await _maybe_await(svc.get_apps())
                apps = []
                for bid, meta in raw.items():
                    apps.append({
                        "bundleId": str(bid),
                        "name": str(meta.get("CFBundleDisplayName") or meta.get("CFBundleName") or bid),
                        "version": meta.get("CFBundleShortVersionString"),
                        "blocked": bool(self._block_sensitive_apps and is_bundle_blocked(str(bid))),
                    })
                return apps
            finally:
                await _close_if_present(ld)
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to list installed apps") from exc

    async def springboard_icons(self, udid):
        self._require_pmd3()
        ld = None
        try:
            from pymobiledevice3.lockdown import create_using_usbmux
            from pymobiledevice3.services.springboard import SpringBoardServicesService
            ld = await _create_usbmux_lockdown(create_using_usbmux, serial=udid)
            async with _use_service(SpringBoardServicesService(ld)) as svc:
                state = await _maybe_await(svc.get_icon_state())
            dock = state[0] if isinstance(state, list) and state else []
            pages = state[1:] if isinstance(state, list) and len(state) > 1 else []
            return {"pages": pages, "dock": dock}
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to read SpringBoard icons") from exc
        finally:
            await _close_if_present(ld)

    async def pair_wifi(self, udid, wifi_host=None, renew_trust=False):
        """Pairs over USB. A pairing that works is left as it is, and one that could not be checked
        (a timeout, a lost connection) is never replaced."""
        udid = validate_udid(udid)
        validated_host = validate_lan_wifi_host(wifi_host) if wifi_host is not None else None
        self._require_pmd3()
        ld = None
        try:
            from pymobiledevice3.lockdown import create_using_usbmux
            from pymobiledevice3.remote import tunnel_service as ts_mod
            rp_cls = getattr(ts_mod, "RemotePairingLockdownService", None)
            if rp_cls is None:
                raise BridgeError(503, "sidecar_unavailable", "USB pairing service unavailable")
            rp_cls = _observed_pairing_service(rp_cls)
            async with self._pair_lock:
                ld = await _open_pairing_lockdown(create_using_usbmux, udid, renew_trust)
                if hasattr(ld, "set_enable_wifi_connections"):
                    await _maybe_await(ld.set_enable_wifi_connections(True))
                else:
                    ld.enable_wifi_connections = True
                await _ensure_pair_record(rp_cls, getattr(ts_mod, "RemotePairingCompletedError", None), ld)
            if validated_host is not None:
                self.set_wifi_host(udid, validated_host)
            return {"udid": udid, "paired": True, "address": validated_host}
        except BridgeError:
            raise
        except Exception as exc:
            _raise_if_trust_error(exc)
            raise BridgeError(502, "upstream_error", "Failed to pair Wi-Fi over USB") from exc
        finally:
            await _close_if_present(ld)

    async def _ensure_keyboard(self, udid, rsd):
        cached = self._kbd_svcs.get(udid)
        if cached is not None:
            return cached
        from pymobiledevice3.remote.core_device import hid_service as hs
        uhid = hs.UniversalHIDServiceService(rsd)
        if hasattr(uhid, "__aenter__"):
            await uhid.__aenter__()
        elif hasattr(uhid, "connect"):
            await _maybe_await(uhid.connect())
        kbd_id = await _maybe_await(uhid.create_keyboard_service())
        settle = float(getattr(hs, "KEYBOARD_ATTACH_SETTLE_SECONDS", 0.3) or 0.0)
        if settle > 0:
            await asyncio.sleep(settle)
        self._kbd_svcs[udid] = (uhid, kbd_id)
        return uhid, kbd_id

    async def _send_hid_key(self, udid, rsd, hid, key, modifiers=()):
        norm_key = normalize_hid_key(key)
        norm_mods = [normalize_hid_modifier(m) for m in modifiers]
        if hasattr(hid, "send_key"):
            await _maybe_await(hid.send_key(norm_key, modifiers=norm_mods))
            return
        from pymobiledevice3.remote.core_device import hid_service as hs
        uhid, kbd_id = await self._ensure_keyboard(udid, rsd)
        mod_map = {
            "shift": getattr(hs, "KEY_LEFT_SHIFT", 225),
            "ctrl": getattr(hs, "KEY_LEFT_CTRL", 224),
            "alt": getattr(hs, "KEY_LEFT_ALT", 226),
            "command": getattr(hs, "KEY_LEFT_GUI", 227),
        }
        named_map = {
            "enter": getattr(hs, "KEY_ENTER", 40),
            "escape": getattr(hs, "KEY_ESC", 41),
            "backspace": getattr(hs, "KEY_BACKSPACE", 42),
            "tab": getattr(hs, "KEY_TAB", 43),
            "space": getattr(hs, "KEY_SPACE", 44),
            "capslock": getattr(hs, "KEY_CAPS_LOCK", 57),
            "f1": getattr(hs, "KEY_F1", 58),
            "f2": getattr(hs, "KEY_F2", 59),
            "f3": getattr(hs, "KEY_F3", 60),
            "f4": getattr(hs, "KEY_F4", 61),
            "f5": getattr(hs, "KEY_F5", 62),
            "f6": getattr(hs, "KEY_F6", 63),
            "f7": getattr(hs, "KEY_F7", 64),
            "f8": getattr(hs, "KEY_F8", 65),
            "f9": getattr(hs, "KEY_F9", 66),
            "f10": getattr(hs, "KEY_F10", 67),
            "f11": getattr(hs, "KEY_F11", 68),
            "f12": getattr(hs, "KEY_F12", 69),
            "insert": getattr(hs, "KEY_INSERT", 73),
            "home": getattr(hs, "KEY_HOME", 74),
            "pageup": getattr(hs, "KEY_PAGE_UP", 75),
            "delete": getattr(hs, "KEY_DELETE", 76),
            "end": getattr(hs, "KEY_END", 77),
            "pagedown": getattr(hs, "KEY_PAGE_DOWN", 78),
            "right": getattr(hs, "KEY_RIGHT", 79),
            "left": getattr(hs, "KEY_LEFT", 80),
            "down": getattr(hs, "KEY_DOWN", 81),
            "up": getattr(hs, "KEY_UP", 82),
            "mute": getattr(hs, "KEY_MUTE", 127),
            "volume-up": getattr(hs, "KEY_VOLUME_UP", 128),
            "volume-down": getattr(hs, "KEY_VOLUME_DOWN", 129),
        }
        codes = []
        for m in norm_mods:
            usage = mod_map.get(m)
            if usage is not None and usage not in codes:
                codes.append(usage)
        low = norm_key.lower()
        if low in named_map:
            codes.append(named_map[low])
        elif len(norm_key) == 1 and norm_key in getattr(hs, "ASCII_TO_HID", {}):
            usage, needs_shift = hs.ASCII_TO_HID[norm_key]
            if needs_shift and mod_map["shift"] not in codes:
                codes.append(mod_map["shift"])
            codes.append(usage)
        else:
            raise BridgeError(400, "invalid_input", "Unsupported keyboard key")
        await _maybe_await(uhid.send_keyboard(kbd_id, codes))
        await _maybe_await(uhid.send_keyboard(kbd_id, ()))

    async def _send_hid_text(self, udid, rsd, hid, text):
        if hasattr(hid, "send_text"):
            await _maybe_await(hid.send_text(text))
            return
        from pymobiledevice3.remote.core_device import hid_service as hs
        uhid, kbd_id = await self._ensure_keyboard(udid, rsd)
        ascii_map = getattr(hs, "ASCII_TO_HID", {})
        shift = getattr(hs, "KEY_LEFT_SHIFT", 225)
        for ch in text:
            if ch not in ascii_map:
                raise BridgeError(400, "invalid_input", "Unsupported ASCII character for HID typing")
            usage, needs_shift = ascii_map[ch]
            codes = (shift, usage) if needs_shift else (usage,)
            await _maybe_await(uhid.send_keyboard(kbd_id, codes))
            await _maybe_await(uhid.send_keyboard(kbd_id, ()))

    async def _send_touch_gesture(self, udid, rsd, hs, gesture_fn, revocation_check=None):
        """Run a touchscreen gesture via UniversalHIDServiceService + touch_session auth gate.

        When a DisplayService video stream is already active for `udid`, backboardd's
        touch auth gate is already open so we reuse the active session directly
        (avoiding a 9022 sensor conflict). Otherwise we wrap the gesture in
        `hid_service.touch_session(rsd)` so touch reports reach UIKit.
        """
        uhid_cls = getattr(hs, "UniversalHIDServiceService", None)
        touch_sess = getattr(hs, "touch_session", None)
        if udid in self._display_svcs or touch_sess is None:
            async with _use_service(uhid_cls(rsd)) as uhid:
                if revocation_check is not None:
                    revocation_check()
                await gesture_fn(uhid)
        else:
            async with touch_sess(rsd) as uhid:
                if revocation_check is not None:
                    revocation_check()
                await gesture_fn(uhid)

    async def send_input(self, udid, command, orientation="rot0", revocation_check=None):
        rsd = await self._ensure_rsd(udid)
        if revocation_check is not None:
            revocation_check()
        ctype = command.get("type")
        if ctype in ("launchApp", "launch_app"):
            bundle_id = command.get("bundleId") or command.get("bundle_id")
            return await self.launch_app(
                udid,
                bundle_id,
                revocation_check=revocation_check,
                block_sensitive_apps=command.get("blockSensitiveApps"),
            )
        if ctype in ("axPress", "ax_press"):
            return await self.ax_press(
                udid,
                label=command.get("label"),
                index=command.get("index"),
                orientation=orientation,
                revocation_check=revocation_check,
            )
        try:
            from pymobiledevice3.remote.core_device import hid_service as hs
            uhid_cls = getattr(hs, "UniversalHIDServiceService", None)
            indigo_cls = getattr(hs, "IndigoHIDService", None)

            async def _ensure_indigo():
                hid = self._hid_svcs.get(udid)
                if hid is None:
                    hid = indigo_cls(rsd)
                    if hasattr(hid, "__aenter__"):
                        await hid.__aenter__()
                    elif hasattr(hid, "connect"):
                        await _maybe_await(hid.connect())
                    self._hid_svcs[udid] = hid
                return hid

            if revocation_check is not None:
                revocation_check()
            if ctype == "tap":
                hx, hy = transform_hid_point(float(command["x"]), float(command["y"]), orientation)
                if uhid_cls is not None and hasattr(uhid_cls, "send_touchscreen"):
                    tx = max(0, min(65535, int(round(hx * 65535))))
                    ty = max(0, min(65535, int(round(hy * 65535))))
                    contact = getattr(hs, "TOUCHSCREEN_STATE_CONTACT", 194)
                    release = getattr(hs, "TOUCHSCREEN_STATE_RELEASE", 2)

                    async def _do_tap(uhid):
                        svc_id = (
                            await _maybe_await(uhid.active_touchscreen_service_id())
                            if hasattr(uhid, "active_touchscreen_service_id")
                            else 257
                        )
                        await _maybe_await(uhid.send_touchscreen(contact, tx, ty, service_id=svc_id))
                        await asyncio.sleep(0.05)
                        await _maybe_await(uhid.send_touchscreen(release, tx, ty, service_id=svc_id))

                    await self._send_touch_gesture(udid, rsd, hs, _do_tap, revocation_check=revocation_check)
                else:
                    hid = await _ensure_indigo()
                    if hasattr(hid, "send_touch"):
                        await _maybe_await(hid.send_touch(hx, hy))
                    else:
                        await _maybe_await(hid.tap(hx, hy))
            elif ctype == "swipe":
                x1, y1 = transform_hid_point(float(command["x1"]), float(command["y1"]), orientation)
                x2, y2 = transform_hid_point(float(command["x2"]), float(command["y2"]), orientation)
                dur = max(0.05, float(command.get("durationMs", 250)) / 1000.0)
                if uhid_cls is not None and hasattr(uhid_cls, "send_touchscreen"):
                    tx1, ty1 = max(0, min(65535, int(round(x1 * 65535)))), max(0, min(65535, int(round(y1 * 65535))))
                    tx2, ty2 = max(0, min(65535, int(round(x2 * 65535)))), max(0, min(65535, int(round(y2 * 65535))))
                    contact = getattr(hs, "TOUCHSCREEN_STATE_CONTACT", 194)
                    release = getattr(hs, "TOUCHSCREEN_STATE_RELEASE", 2)
                    steps = max(4, min(30, int(round(dur / 0.016))))

                    async def _do_swipe(uhid):
                        svc_id = (
                            await _maybe_await(uhid.active_touchscreen_service_id())
                            if hasattr(uhid, "active_touchscreen_service_id")
                            else 257
                        )
                        for idx in range(steps + 1):
                            if revocation_check is not None:
                                revocation_check()
                            frac = idx / float(steps)
                            cx = int(round(tx1 + (tx2 - tx1) * frac))
                            cy = int(round(ty1 + (ty2 - ty1) * frac))
                            await _maybe_await(uhid.send_touchscreen(contact, cx, cy, service_id=svc_id))
                            if idx < steps:
                                await asyncio.sleep(dur / float(steps))
                        await _maybe_await(uhid.send_touchscreen(release, tx2, ty2, service_id=svc_id))

                    await self._send_touch_gesture(udid, rsd, hs, _do_swipe, revocation_check=revocation_check)
                else:
                    hid = await _ensure_indigo()
                    if hasattr(hid, "send_swipe"):
                        await _maybe_await(hid.send_swipe(x1, y1, x2, y2, duration=dur))
                    else:
                        await _maybe_await(hid.drag(x1, y1, x2, y2, duration=dur))
            elif ctype in ("typeText", "type_text"):
                text = str(command.get("text", ""))
                explicit_strategy = command.get("strategy")
                strategy = explicit_strategy or select_text_input_strategy(text)
                hid = await _ensure_indigo() if indigo_cls is not None and uhid_cls is None else None
                if strategy == "pasteboard_cmd_v":
                    try:
                        from pymobiledevice3.remote.core_device import pasteboard_service as pb_mod
                        async with _use_service(pb_mod.PasteboardService(rsd)) as pb:
                            if revocation_check is not None:
                                revocation_check()
                            if hasattr(pb, "set") and hasattr(pb_mod, "text_item"):
                                await _maybe_await(
                                    pb.set(
                                        [pb_mod.text_item(text)],
                                        getattr(pb_mod, "GENERAL_PASTEBOARD", "general"),
                                    )
                                )
                            elif hasattr(pb, "set_text"):
                                await _maybe_await(pb.set_text(text))
                            else:
                                await _maybe_await(
                                    pb.set_pasteboard(
                                        pb_mod.PasteboardContent(
                                            [pb_mod.data_item("public.utf8-plain-text", text.encode("utf-8"))]
                                        )
                                    )
                                )
                        if revocation_check is not None:
                            revocation_check()
                        await self._send_hid_key(udid, rsd, hid, "v", modifiers=["command"])
                    except BridgeError:
                        raise
                    except Exception:
                        if explicit_strategy is None and text.isascii():
                            await self._send_hid_text(udid, rsd, hid, text)
                        else:
                            raise
                else:
                    await self._send_hid_text(udid, rsd, hid, text)
            elif ctype in ("keyPress", "key_press"):
                norm_key = normalize_hid_key(command.get("key", ""))
                modifiers = list(command.get("modifiers") or [])
                if not modifiers and norm_key in _HARDWARE_KEYPRESS_BUTTONS and indigo_cls is not None:
                    hid = await _ensure_indigo()
                    page, code, hold = _NAMED_BUTTONS[norm_key]
                    down = getattr(hs, "HID_BUTTON_STATE_DOWN", 1)
                    up = getattr(hs, "HID_BUTTON_STATE_UP", 0)
                    await _maybe_await(hid.send_button(page, code, down))
                    await asyncio.sleep(hold)
                    await _maybe_await(hid.send_button(page, code, up))
                else:
                    hid = await _ensure_indigo() if indigo_cls is not None and uhid_cls is None else None
                    await self._send_hid_key(udid, rsd, hid, norm_key, modifiers=modifiers)
            elif ctype == "button":
                name = normalize_hardware_button(command.get("name", ""))
                if name not in _NAMED_BUTTONS:
                    raise BridgeError(400, "invalid_input", "Unsupported hardware button")
                hid = await _ensure_indigo()
                page, code, hold = _NAMED_BUTTONS[name]
                down = getattr(hs, "HID_BUTTON_STATE_DOWN", 1)
                up = getattr(hs, "HID_BUTTON_STATE_UP", 0)
                await _maybe_await(hid.send_button(page, code, down))
                await asyncio.sleep(hold)
                await _maybe_await(hid.send_button(page, code, up))
            else:
                raise BridgeError(400, "invalid_input", "Unsupported input command")
        except BridgeError:
            raise
        except Exception as exc:
            if self._is_9022_error(exc):
                raise BridgeError(
                    409,
                    "sensor_conflict_9022",
                    "Device camera/media sensor is busy (error 9022); call stop-all-streams",
                ) from exc
            raise BridgeError(502, "upstream_error", "Failed to inject HID input") from exc

    async def launch_app(
        self, udid, bundle_id, revocation_check=None, block_sensitive_apps=None, protected_apps=None
    ):
        effective_block = (
            self._block_sensitive_apps
            if block_sensitive_apps is None
            else bool(block_sensitive_apps)
        )
        if is_blocked_for_agents(bundle_id, effective_block, protected_apps):
            raise BridgeError(403, "blocked_bundle", "App is blocked")
        rsd = await self._ensure_rsd(udid)
        if revocation_check is not None:
            revocation_check()
        try:
            from pymobiledevice3.remote.core_device.app_service import AppServiceService
            async with _use_service(AppServiceService(rsd)) as apps:
                if revocation_check is not None:
                    revocation_check()
                launch_kwargs = {}
                try:
                    if "kill_existing" in inspect.signature(apps.launch_application).parameters:
                        launch_kwargs["kill_existing"] = False
                except (TypeError, ValueError):
                    pass
                await _maybe_await(apps.launch_application(bundle_id, **launch_kwargs))
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to launch app") from exc

    async def release_hid(self, udid):
        kbd = self._kbd_svcs.pop(udid, None)
        if kbd is not None:
            uhid = kbd[0]
            try:
                if hasattr(uhid, "__aexit__"):
                    await asyncio.wait_for(uhid.__aexit__(None, None, None), timeout=3)
                else:
                    await asyncio.wait_for(_close_if_present(uhid), timeout=3)
            except Exception:
                pass
        hid = self._hid_svcs.pop(udid, None)
        if hid is not None:
            try:
                if hasattr(hid, "__aexit__"):
                    await asyncio.wait_for(hid.__aexit__(None, None, None), timeout=3)
                else:
                    await asyncio.wait_for(_close_if_present(hid), timeout=3)
            except Exception:
                pass

    def _display_lock_for(self, udid):
        return self._display_locks.setdefault(udid, asyncio.Lock())

    def _stream_owner_lock_for(self, udid):
        return self._stream_owner_locks.setdefault(udid, asyncio.Lock())

    async def _close_display_service(self, svc, stop_all=True, identifiers=None, skip_stop=False):
        if svc is None:
            return
        first_err = None
        if not skip_stop:
            try:
                stop_fn = getattr(svc, "stop_media_stream", None)
                if stop_fn is not None:
                    kwargs = {"stop_all": stop_all}
                    if not stop_all and identifiers:
                        try:
                            if "identifiers" in inspect.signature(stop_fn).parameters:
                                kwargs["identifiers"] = list(identifiers)
                        except (TypeError, ValueError):
                            pass
                    await _maybe_await(stop_fn(**kwargs))
            except Exception as exc:
                first_err = exc
        try:
            if hasattr(svc, "__aexit__"):
                await svc.__aexit__(None, None, None)
            else:
                await _close_if_present(svc)
        except Exception as exc:
            if first_err is None:
                first_err = exc
        if first_err is not None:
            raise first_err

    async def _preempt_active_stream_locked(self, udid, timeout=5.0, preserve_cache=True):
        prev = self._active_streams.get(udid)
        if prev is None:
            return None
        if preserve_cache:
            prev["preempted"] = True
        prev["stop_event"].set()
        with contextlib.suppress(asyncio.TimeoutError):
            await asyncio.wait_for(prev["done_event"].wait(), timeout=timeout)
        return prev

    async def stop_media_stream(self, udid, stop_all=True):
        async with self._stream_owner_lock_for(udid):
            prev = await self._preempt_active_stream_locked(udid, preserve_cache=False)
            self._evict_cached_keyframe(udid)
            async with self._display_lock_for(udid):
                svc = self._display_svcs.pop(udid, None)
                rsd = self._rsds.get(udid)
                if svc is None and rsd is None:
                    return
                try:
                    if svc is not None:
                        await self._close_display_service(svc, stop_all=stop_all)
                    elif prev is None or not prev.get("stopped_cleanly"):
                        from pymobiledevice3.remote.core_device.display_service import DisplayService
                        await _maybe_await(DisplayService.stop_all_streams(rsd))
                except Exception as exc:
                    raise BridgeError(502, "upstream_error", "Failed to stop media stream") from exc

    async def start_video_stream(self, udid, ios_version=None, register=True):
        rsd = await self._ensure_rsd(udid)
        async with self._display_lock_for(udid):
            old_svc = self._display_svcs.pop(udid, None)
            if old_svc is not None:
                with contextlib.suppress(Exception):
                    await asyncio.wait_for(
                        self._close_display_service(old_svc, stop_all=False),
                        timeout=5.0,
                    )
            try:
                from pymobiledevice3.remote.core_device.display_service import (
                    DisplayService,
                    require_video_stream_support,
                )
                require_video_stream_support(rsd)
                build_display_stream_options(None)
                svc = DisplayService(rsd)
                if hasattr(svc, "__aenter__"):
                    await svc.__aenter__()
                elif hasattr(svc, "connect"):
                    await _maybe_await(svc.connect())
                if register:
                    self._display_svcs[udid] = svc
                return svc
            except BridgeError:
                raise
            except Exception as exc:
                if self._is_9022_error(exc):
                    raise BridgeError(409, "sensor_conflict_9022", "Device camera/media sensor is busy (error 9022); call stop-all-streams") from exc
                raise BridgeError(502, "upstream_error", "Failed to start video stream") from exc

    async def iter_stream_frames(self, udid, stream_fmt="hvcc", rtp_source=None):
        """Stream live HEVC frames via UDP RTP -> RFC 7798 depacketizer -> GHEV/MJPEG.

        When `rtp_source` is None, opens a transport-aware media receiver via
        `screen_stream.open_media_receiver`, starts
        `DisplayService.start_video_stream(..., ltrp_enabled=False)`, runs a
        1 Hz RTCP RR + rate-limited PLI loop, and yields binary WebCodecs frames.
        """
        stream_fmt = normalize_stream_format(stream_fmt)
        depacketizer = HevcRtpDepacketizer()
        reorder = RtpReorderBuffer(clock=self._clock)
        ts_unwrapper = RtpTimestampUnwrapper(DISPLAYSERVICE_RTP_CLOCK_HZ)
        rtcp_ctrl = RtcpFeedbackController(interval=1.0)
        mjpeg_transcoder = _MjpegHevcTranscoder() if stream_fmt == "mjpeg" else None
        emitted_irap_ts = None
        hvcc_sent = False
        last_hvcc_revision = -1
        discontinuity_pending = False
        awaiting_live_irap = False

        async def _encode_au(ts, nals, *, ts_us_override=None, param_sets_override=None, cache_udid=True):
            nonlocal emitted_irap_ts, hvcc_sent, last_hvcc_revision, discontinuity_pending
            ps = param_sets_override if param_sets_override is not None else depacketizer.parameter_sets
            is_key = any(_nal_type(n) in _IRAP_NAL_TYPES for n in nals)
            ts_us = ts_us_override if ts_us_override is not None else ts_unwrapper.unwrap_to_us(ts)
            disc_flag = _WEBCODECS_FLAG_DISCONTINUITY if discontinuity_pending else 0
            if param_sets_override is None and cache_udid:
                cached = self._cached_keyframes.get(udid)
                if cached is not None and cached["param_revision"] != depacketizer.param_revision:
                    self._evict_cached_keyframe(udid)
                if is_key and all(k in ps for k in (32, 33, 34)):
                    self._store_cached_keyframe(udid, ps, nals, ts_us, depacketizer.param_revision)
            if stream_fmt == "mjpeg":
                if discontinuity_pending or depacketizer.param_revision != last_hvcc_revision:
                    mjpeg_transcoder.reset()
                    last_hvcc_revision = depacketizer.param_revision
                discontinuity_pending = False
                annexb, _, _, next_emitted = annexb_nals(
                    nals, ps, emitted_irap_ts, ts
                )
                if ts is not None:
                    emitted_irap_ts = next_emitted
                return await asyncio.to_thread(mjpeg_transcoder.decode_to_jpeg, annexb)
            if stream_fmt == "annexb":
                discontinuity_pending = False
                payload, has_irap, has_ps, next_emitted = annexb_nals(
                    nals, ps, emitted_irap_ts, ts
                )
                if ts is not None:
                    emitted_irap_ts = next_emitted
                flags = (
                    (_WEBCODECS_FLAG_KEYFRAME if has_irap else 0)
                    | (_WEBCODECS_FLAG_HAS_PARAM_SETS if has_ps else 0)
                    | disc_flag
                )
                return ghev_envelope(payload, ts_us, flags=flags)
            # Preferred hvcC + 4-byte BE length-prefixed NALUs for Chromium VideoToolbox
            need_hvcc = (
                not hvcc_sent
                or depacketizer.param_revision != last_hvcc_revision
                or discontinuity_pending
            )
            discontinuity_pending = False
            flags = (
                _WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED
                | (_WEBCODECS_FLAG_KEYFRAME if is_key else 0)
                | disc_flag
            )
            out_prefix = b""
            if need_hvcc and all(k in ps for k in (32, 33, 34)):
                hvcc = build_hvcc_config(ps[32], ps[33], ps[34])
                out_prefix = struct.pack("!I", len(hvcc)) + hvcc
                flags |= _WEBCODECS_FLAG_HAS_PARAM_SETS
                hvcc_sent = True
                last_hvcc_revision = depacketizer.param_revision
            return ghev_envelope(out_prefix + length_prefixed_nals(nals), ts_us, flags=flags)

        if rtp_source is not None:
            async for pkt in rtp_source:
                for ordered_pkt in reorder.push(pkt):
                    try:
                        au = depacketizer.feed(ordered_pkt)
                    except ValueError:
                        discontinuity_pending = True
                        continue
                    if depacketizer.take_loss_event():
                        discontinuity_pending = True
                    if au is not None:
                        frame = await _encode_au(au[0], au[1], cache_udid=False)
                        if frame is not None:
                            yield frame
            for ordered_pkt in reorder.flush_all():
                try:
                    au = depacketizer.feed(ordered_pkt)
                except ValueError:
                    discontinuity_pending = True
                    continue
                if depacketizer.take_loss_event():
                    discontinuity_pending = True
                if au is not None:
                    frame = await _encode_au(au[0], au[1], cache_udid=False)
                    if frame is not None:
                        yield frame
            return

        rsd = await self._ensure_rsd(udid)
        local_ssrc = uuid.uuid4().int & 0xFFFFFFFF
        remote_ssrc = None
        stop_identifiers = None
        rtcp_dest = None
        tunnel_entry = self._tunnels.get(udid)
        rsd_service = getattr(rsd, "service", None)
        rsd_addr = getattr(rsd_service, "address", None)
        sender_ip = (
            rsd_addr[0]
            if isinstance(rsd_addr, (tuple, list)) and rsd_addr
            else (getattr(tunnel_entry[1], "address", "::1") if tunnel_entry and tunnel_entry[0] != "preferred" else "::1")
        )
        transport = None
        rr_task = None
        recv_task = None
        stop_waiter = None
        svc = None
        started_remote_stream = False
        stop_event = asyncio.Event()
        done_event = asyncio.Event()
        stream_entry = None
        try:
            from pymobiledevice3.remote.core_device.screen_stream import open_media_receiver
            async with self._stream_owner_lock_for(udid):
                await self._preempt_active_stream_locked(udid)
                svc = await self.start_video_stream(udid, register=False)
                try:
                    transport, receiver_ip = open_media_receiver(
                        svc, (4 * 1024 * 1024, 1 * 1024 * 1024)
                    )
                    receiver_port = transport.port
                    answer = await _maybe_await(
                        svc.start_video_stream(
                            receiver_ip=receiver_ip,
                            receiver_port=receiver_port,
                            sender_ip=sender_ip,
                            ltrp_enabled=False,
                        )
                    )
                except BridgeError:
                    raise
                except Exception as exc:
                    if self._is_9022_error(exc):
                        raise BridgeError(
                            409,
                            "sensor_conflict_9022",
                            "Device camera/media sensor is busy (error 9022); call stop-all-streams",
                        ) from exc
                    raise BridgeError(502, "upstream_error", "Failed to start video stream") from exc
                started_remote_stream = True
                if isinstance(answer, dict):
                    conn = answer.get("connection")
                    stream_cfg = conn.get("streamConfig", {}) if isinstance(conn, dict) else {}
                    cfg_source_ip = stream_cfg.get("SourceIP") or sender_ip
                    rtcp_port = int(stream_cfg.get("RTCPRemotePort") or stream_cfg.get("SourcePort") or 0)
                    if rtcp_port:
                        rtcp_dest = (cfg_source_ip, rtcp_port)
                    if stream_cfg.get("RemoteSSRC"):
                        local_ssrc = int(stream_cfg["RemoteSSRC"])
                        stop_identifiers = [local_ssrc]
                    if stream_cfg.get("LocalSSRC"):
                        remote_ssrc = int(stream_cfg["LocalSSRC"])
                self._stream_gen += 1
                stream_entry = {
                    "gen": self._stream_gen,
                    "stop_event": stop_event,
                    "done_event": done_event,
                    "svc": svc,
                    "stop_identifiers": stop_identifiers,
                    "preempted": False,
                    "stopped_cleanly": False,
                }
                async with self._display_lock_for(udid):
                    self._display_svcs[udid] = svc
                    self._active_streams[udid] = stream_entry

            # Instant replay of fresh cached (VPS/SPS/PPS + latest IDR) on viewer handoff only
            # (TTL <= 5s, unlocked device). Marks discontinuity_pending + awaiting_live_irap so
            # cross-session non-IRAP P-frames cannot decode against the cached IDR.
            cached_kf = self._get_cached_keyframe(udid)
            if cached_kf is not None:
                replay_frame = await _encode_au(
                    None,
                    cached_kf["nals"],
                    ts_us_override=cached_kf["ts_us"],
                    param_sets_override=cached_kf["param_sets"],
                    cache_udid=False,
                )
                if replay_frame is not None:
                    yield replay_frame
                    discontinuity_pending = True
                    awaiting_live_irap = True

            async def _rtcp_rr_loop():
                try:
                    while not stop_event.is_set():
                        await asyncio.sleep(self._rtcp_rr_interval_secs)
                        if stop_event.is_set():
                            break
                        target_ssrc = depacketizer.ssrc if depacketizer.ssrc is not None else remote_ssrc
                        if rtcp_dest is not None and target_ssrc is not None:
                            rr = build_rtcp_rr(local_ssrc, target_ssrc)
                            await _maybe_await(transport.sendto(rr, rtcp_dest[0], rtcp_dest[1]))
                except asyncio.CancelledError:
                    raise
                except Exception:
                    return

            async def _process_ordered_packets(ordered_pkts):
                nonlocal discontinuity_pending, awaiting_live_irap
                emitted_frames = []
                for ordered_pkt in ordered_pkts:
                    try:
                        au = depacketizer.feed(ordered_pkt)
                    except ValueError:
                        discontinuity_pending = True
                        au = None
                    if depacketizer.take_loss_event():
                        discontinuity_pending = True
                    target_ssrc = depacketizer.ssrc if depacketizer.ssrc is not None else remote_ssrc
                    if depacketizer.needs_pli:
                        if rtcp_dest is not None and target_ssrc is not None:
                            pli = rtcp_ctrl.pli(local_ssrc, target_ssrc)
                            if pli is not None:
                                try:
                                    await _maybe_await(transport.sendto(pli, rtcp_dest[0], rtcp_dest[1]))
                                    depacketizer.needs_pli = False
                                except Exception:
                                    pass
                        else:
                            depacketizer.needs_pli = False
                    if au is not None:
                        if awaiting_live_irap:
                            is_live_irap = any(_nal_type(n) in _IRAP_NAL_TYPES for n in au[1])
                            if not is_live_irap:
                                # Block non-IRAP P-frames until the new live session produces a fresh IRAP.
                                if rtcp_dest is not None and target_ssrc is not None:
                                    pli = rtcp_ctrl.pli(local_ssrc, target_ssrc)
                                    if pli is not None:
                                        with contextlib.suppress(Exception):
                                            await _maybe_await(transport.sendto(pli, rtcp_dest[0], rtcp_dest[1]))
                                continue
                            awaiting_live_irap = False
                        frame = await _encode_au(au[0], au[1])
                        if frame is not None:
                            emitted_frames.append(frame)
                return emitted_frames

            rr_task = asyncio.create_task(_rtcp_rr_loop())
            stop_waiter = asyncio.create_task(stop_event.wait())
            while not stop_event.is_set():
                if recv_task is None:
                    recv_task = asyncio.ensure_future(_maybe_await(transport.recv()))
                wait_timeout = self._stream_recv_poll_secs
                deadline_rem = reorder.time_until_deadline()
                if deadline_rem is not None:
                    wait_timeout = min(wait_timeout, deadline_rem)
                done, _ = await asyncio.wait(
                    {recv_task, stop_waiter},
                    timeout=wait_timeout,
                    return_when=asyncio.FIRST_COMPLETED,
                )
                if stop_waiter in done or stop_event.is_set():
                    break
                if recv_task not in done:
                    expired = reorder.flush_expired()
                    if expired:
                        for frame in await _process_ordered_packets(expired):
                            yield frame
                    continue
                pkt = recv_task.result()
                recv_task = None
                if not pkt:
                    for frame in await _process_ordered_packets(reorder.flush_all()):
                        yield frame
                    break
                for frame in await _process_ordered_packets(reorder.push(pkt)):
                    yield frame
        finally:
            stop_event.set()
            if stream_entry is None or not stream_entry.get("preempted"):
                # Normal viewer disconnect (not a viewer handoff/preemption): discard cached keyframe immediately.
                self._evict_cached_keyframe(udid)
            for task in (recv_task, stop_waiter, rr_task):
                if task is not None and not task.done():
                    task.cancel()
                if task is not None:
                    with contextlib.suppress(asyncio.CancelledError, Exception):
                        await task
            await _close_if_present(transport)
            if svc is not None:
                stopped_cleanly = False
                if not started_remote_stream:
                    # Never invoke stop_media_stream when start_video_stream failed (e.g. 9022),
                    # so we never kill another client's active stream.
                    with contextlib.suppress(Exception):
                        await asyncio.wait_for(
                            self._close_display_service(svc, stop_all=False, skip_stop=True),
                            timeout=5.0,
                        )
                else:
                    try:
                        async with self._display_lock_for(udid):
                            if self._display_svcs.get(udid) is svc:
                                self._display_svcs.pop(udid, None)
                                await asyncio.wait_for(
                                    self._close_display_service(
                                        svc,
                                        stop_all=False,
                                        identifiers=stop_identifiers,
                                    ),
                                    timeout=5.0,
                                )
                                stopped_cleanly = True
                            if (
                                stream_entry is not None
                                and self._active_streams.get(udid) is stream_entry
                            ):
                                self._active_streams.pop(udid, None)
                    except Exception:
                        async with self._display_lock_for(udid):
                            if (
                                stream_entry is not None
                                and self._active_streams.get(udid) is stream_entry
                            ):
                                self._active_streams.pop(udid, None)
                if stream_entry is not None:
                    stream_entry["stopped_cleanly"] = stopped_cleanly
            elif stream_entry is not None:
                async with self._display_lock_for(udid):
                    if self._active_streams.get(udid) is stream_entry:
                        self._active_streams.pop(udid, None)
            done_event.set()

    async def close_tunnel(self, udid):
        await self.stop_keep_awake(udid)
        self._evict_cached_keyframe(udid)
        self._device_locked.pop(udid, None)
        prev = self._active_streams.get(udid)
        if prev is not None:
            prev["preempted"] = False
            prev["stop_event"].set()
            with contextlib.suppress(asyncio.TimeoutError, Exception):
                await asyncio.wait_for(prev["done_event"].wait(), timeout=3.0)
        async with self._display_lock_for(udid):
            svc = self._display_svcs.pop(udid, None)
            if svc is not None:
                with contextlib.suppress(asyncio.TimeoutError, Exception):
                    await asyncio.wait_for(
                        self._close_display_service(svc, stop_all=False),
                        timeout=3.0,
                    )
        await self._close_screen_capture_service(udid)
        await self.release_hid(udid)
        self._rsd_hosts.pop(udid, None)
        rsd = self._rsds.pop(udid, None)
        entry = self._tunnels.pop(udid, None)
        if entry is not None and entry[0] == "preferred":
            handle = entry[1]
            try:
                await asyncio.wait_for(_close_if_present(handle), timeout=5)
            except Exception:
                pass
            return
        if rsd is not None:
            try:
                await asyncio.wait_for(_maybe_await(rsd.close()), timeout=5)
            except Exception:
                pass
        if entry is not None:
            tunnel_ctx = entry[0]
            tunnel = entry[1]
            owner = entry[2] if len(entry) > 2 else None
            try:
                if hasattr(tunnel, "aclose"):
                    await asyncio.wait_for(_maybe_await(tunnel.aclose()), timeout=5)
                elif tunnel_ctx is not None and hasattr(tunnel_ctx, "__aexit__"):
                    await asyncio.wait_for(tunnel_ctx.__aexit__(None, None, None), timeout=5)
            except Exception:
                pass
            try:
                await asyncio.wait_for(_close_if_present(owner), timeout=5)
            except Exception:
                pass


class DeviceBridgeManager:
    """Single-owner per-UDID CoreDevice bridge manager with injectable adapter."""

    def __init__(self, transport_adapter=None):
        self.locks = {}
        self.tunnels = {}
        self.transport_adapter = transport_adapter or CoreDeviceTransportAdapter()
        self._last_png = {}
        self._last_obs_id = {}
        self._revoked_epochs = {}
        self._background = set()
        self.block_sensitive_apps = (
            os.environ.get("GOAT_PHYSICAL_IOS_BLOCK_SENSITIVE_APPS", "").strip().lower()
            in ("1", "true", "yes")
        )
        if hasattr(self.transport_adapter, "set_block_sensitive_apps"):
            self.transport_adapter.set_block_sensitive_apps(self.block_sensitive_apps)

    def set_block_sensitive_apps(self, enabled):
        self.block_sensitive_apps = bool(enabled)
        if hasattr(self.transport_adapter, "set_block_sensitive_apps"):
            self.transport_adapter.set_block_sensitive_apps(self.block_sensitive_apps)
        return self.block_sensitive_apps

    def set_wifi_host(self, udid, wifi_host):
        udid = validate_udid(udid)
        validated = validate_lan_wifi_host(wifi_host)
        if hasattr(self.transport_adapter, "set_wifi_host"):
            self.transport_adapter.set_wifi_host(udid, validated)
        return validated

    def revoke_control(self, udid, epoch):
        """Record control revocation immediately WITHOUT waiting on the per-UDID lock."""
        udid = validate_udid(udid)
        epoch_int = int(epoch)
        prev = self._revoked_epochs.get(udid, 0)
        if epoch_int > prev:
            self._revoked_epochs[udid] = epoch_int
        return self._revoked_epochs[udid]

    def _check_control_epoch(self, udid, control_epoch):
        if control_epoch is not None and int(control_epoch) < self._revoked_epochs.get(udid, 0):
            raise BridgeError(409, "device_paused", "Control was revoked before HID injection")

    def lock_for(self, udid):
        udid = validate_udid(udid)
        return self.locks.setdefault(udid, asyncio.Lock())

    async def list_devices(self):
        return await _maybe_await(self.transport_adapter.list_devices())

    async def foreground_state(self, udid):
        udid = validate_udid(udid)
        return await _maybe_await(self.transport_adapter.foreground_state(udid))

    async def screenshot_png(self, udid):
        udid = validate_udid(udid)
        return await _maybe_await(self.transport_adapter.screenshot_png(udid))

    async def observe(self, udid, opts):
        udid = validate_udid(udid)
        async with self.lock_for(udid):
            png = await _maybe_await(self.transport_adapter.screenshot_png(udid))
            fg = await _maybe_await(self.transport_adapter.foreground_state(udid))
            prev_png = self._last_png.get(udid)
            prev_obs = self._last_obs_id.get(udid)
            diff_ratio = 0.0
            changed = prev_png is None
            width, height = 1, 1
            try:
                from PIL import Image
                img = Image.open(io.BytesIO(png))
                width, height = img.size
                if prev_png is not None:
                    diff_ratio = compute_frame_diff_ratio(prev_png, png, status_bar_fraction=0.0)
                    changed = diff_ratio > 0.001
            except ImportError:
                pass
            ocr_items, ocr_available = ([], False)
            if opts.get("includeOcr", True):
                ocr_items, ocr_available = await run_optional_ocr(png, width, height)
            ax_items = []
            if opts.get("includeAx", True):
                ax_fn = self.transport_adapter.ax_elements
                ax_kwargs = {"ax_include_frames": bool(opts.get("axIncludeFrames", False))}
                try:
                    if "before_png" in inspect.signature(ax_fn).parameters:
                        ax_kwargs["before_png"] = png
                except (TypeError, ValueError):
                    pass
                ax_items = await _maybe_await(ax_fn(udid, **ax_kwargs))
            elements = match_ocr_and_ax_elements(ocr_items, ax_items)
            image_out = None
            if opts.get("includeImage", False):
                out_png = overlay_grid_png(png) if opts.get("includeGrid", False) else png
                image_out = base64.b64encode(out_png).decode("ascii")
            obs_id = f"obs-{uuid.uuid4().hex[:12]}"
            self._last_png[udid] = png
            self._last_obs_id[udid] = obs_id
            scale = 2.0 if width >= 1400 else 3.0
            device_class = "ipad" if width >= 1400 else "iphone"
            return {
                "observationId": obs_id,
                "geometry": {
                    "width": width,
                    "height": height,
                    "pointWidth": round(width / scale, 2),
                    "pointHeight": round(height / scale, 2),
                    "scale": scale,
                    "scaleEstimated": True,
                    "orientation": "portrait",
                    "deviceClass": device_class,
                },
                "screenDiff": {
                    "changed": changed,
                    "diffRatio": round(diff_ratio, 6),
                    "previousObservationId": prev_obs,
                },
                "elements": elements,
                "ocrAvailable": ocr_available,
                "incomingCallDetected": bool(fg.get("incomingCallDetected", False)),
                "topBannerDetected": bool(fg.get("topBannerDetected", False)),
                "foregroundBundleId": fg.get("bundleId"),
                "locked": bool(fg.get("locked", False)),
                "imagePngBase64": image_out,
            }

    async def wait_stable(self, udid, opts):
        udid = validate_udid(udid)
        stable_ms = max(0, int(opts.get("stableMs", 500)))
        timeout_ms = max(1, int(opts.get("timeoutMs", 5000)))
        threshold = float(opts.get("diffThreshold", 0.01))
        start = time.monotonic()
        stable_since = None
        prev = await self.screenshot_png(udid)
        frames = 1
        last_diff = 1.0
        while True:
            elapsed_ms = int((time.monotonic() - start) * 1000)
            if elapsed_ms >= timeout_ms:
                return {"settled": False, "elapsedMs": elapsed_ms, "framesChecked": frames, "finalDiffRatio": last_diff}
            await asyncio.sleep(min(0.1, max(0.01, stable_ms / 1000.0 / 3.0)))
            cur = await self.screenshot_png(udid)
            frames += 1
            last_diff = compute_frame_diff_ratio(prev, cur, status_bar_fraction=0.0)
            prev = cur
            now = time.monotonic()
            if last_diff <= threshold:
                if stable_since is None:
                    stable_since = now
                if int((now - stable_since) * 1000) >= stable_ms:
                    return {"settled": True, "elapsedMs": int((now - start) * 1000), "framesChecked": frames, "finalDiffRatio": last_diff}
            else:
                stable_since = None

    async def wait_auth(self, udid, opts):
        udid = validate_udid(udid)
        timeout_ms = max(1, int(opts.get("timeoutMs", 15000)))
        status_frac = float(opts.get("statusBarFraction", 0.08))
        threshold = float(opts.get("diffThreshold", 0.02))
        start = time.monotonic()
        baseline = await self.screenshot_png(udid)
        last_diff = 0.0
        while True:
            elapsed_ms = int((time.monotonic() - start) * 1000)
            fg = await self.foreground_state(udid)
            cur = await self.screenshot_png(udid)
            last_diff = compute_frame_diff_ratio(baseline, cur, status_bar_fraction=status_frac)
            if not fg.get("locked", False) and last_diff >= threshold:
                return {"settled": True, "elapsedMs": elapsed_ms, "locked": False, "nonStatusBarDiffRatio": last_diff}
            if elapsed_ms >= timeout_ms:
                return {"settled": False, "elapsedMs": elapsed_ms, "locked": bool(fg.get("locked", False)), "nonStatusBarDiffRatio": last_diff}
            await asyncio.sleep(0.1)

    async def list_apps(self, udid):
        udid = validate_udid(udid)
        return await _maybe_await(self.transport_adapter.list_apps(udid))

    async def springboard_icons(self, udid):
        udid = validate_udid(udid)
        return await _maybe_await(self.transport_adapter.springboard_icons(udid))

    async def ax_elements(self, udid, ax_include_frames=False):
        udid = validate_udid(udid)
        return await _maybe_await(
            self.transport_adapter.ax_elements(udid, ax_include_frames=bool(ax_include_frames))
        )

    # Below the 30 s the host process waits, so nothing is changed after it gave up.
    PAIR_TIMEOUT_SECS = 27.0

    async def pair_wifi(self, udid, wifi_host=None, tailnet=False, renew_trust=False):
        """`tailnet` is set by the host process after it checked the address against its tailnet."""
        udid = validate_udid(udid)
        adapter = self.transport_adapter
        if wifi_host is not None:
            wifi_host = validate_tailnet_host(wifi_host) if tailnet else validate_lan_wifi_host(wifi_host)

        async def _pair():
            if wifi_host is None or not tailnet:
                return await _maybe_await(
                    adapter.pair_wifi(udid, wifi_host=wifi_host, renew_trust=renew_trust))
            paired = await _maybe_await(adapter.pair_wifi(udid, renew_trust=renew_trust))
            async with self.lock_for(udid):
                port = await adapter.open_tailnet(udid, wifi_host)
            return {**paired, "address": wifi_host, "tailnetPort": port}

        try:
            return await asyncio.wait_for(_pair(), timeout=self.PAIR_TIMEOUT_SECS)
        except asyncio.TimeoutError as exc:
            raise BridgeError(504, "timeout", "Pairing took too long. Try again.") from exc

    async def follow_wifi_headers(self, udid, headers):
        """Uses the address the host process sends with a request. A tailnet address comes with its
        port each time; without one, the address is no longer allowed and its tunnel closes."""
        host, port = headers.get("x-goat-wifi-host"), headers.get("x-goat-tailnet-port")
        adapter = self.transport_adapter
        if host is not None and port is not None:
            adapter.set_tailnet_host(udid, host, port)
            return
        if hasattr(adapter, "forget_tailnet_host") and adapter.forget_tailnet_host(udid):
            await self.close_tunnel(udid)
        if host is not None:
            self.set_wifi_host(udid, host)

    async def _enforce_sidecar_foreground_guard(
        self, udid, block_sensitive_apps=None, operator_input=False, protected_apps=None
    ):
        """Final fail-closed authorization check under the per-UDID sidecar lock.

        Agent input fails closed on locked/unknown screens and incoming calls. Authenticated
        operator input (the person) proceeds on both, so the person can unlock, authenticate and
        answer calls. Sensitive-app foreground blocking is opt-in (default False for hands-free
        execution) and follows the request; the host never requests it for operator input.
        """
        fg = await _maybe_await(self.transport_adapter.foreground_state(udid))
        if not isinstance(fg, dict) or (not operator_input and fg.get("locked") is not False):
            raise BridgeError(409, "device_locked", "Device is locked")
        if not operator_input and fg.get("incomingCallDetected"):
            raise BridgeError(409, "incoming_call_active", "Incoming call is active")
        effective_block = (
            self.block_sensitive_apps
            if block_sensitive_apps is None
            else bool(block_sensitive_apps)
        )
        on_screen = [b for b in (fg.get("bundleId"), *(fg.get("observedBundleIds") or ())) if b]
        if any(is_blocked_for_agents(b, effective_block, protected_apps) for b in on_screen):
            raise BridgeError(403, "blocked_bundle", "App is blocked")
        added = protected_apps.get("added") if isinstance(protected_apps, dict) else None
        if not on_screen and not operator_input and (effective_block or added):
            raise BridgeError(409, "foreground_unknown", "The app on the screen is unknown")

    async def send_input(
        self, udid, command, orientation="rot0", control_epoch=None, block_sensitive_apps=None,
        operator_input=False, protected_apps=None
    ):
        udid = validate_udid(udid)
        self._check_control_epoch(udid, control_epoch)
        check = lambda: self._check_control_epoch(udid, control_epoch)
        async with self.lock_for(udid):
            check()
            await self._enforce_sidecar_foreground_guard(
                udid, block_sensitive_apps=block_sensitive_apps, operator_input=operator_input,
                protected_apps=protected_apps
            )
            check()
            fn = self.transport_adapter.send_input
            sig = inspect.signature(fn)
            if "revocation_check" in sig.parameters:
                await _maybe_await(fn(udid, command, orientation=orientation, revocation_check=check))
            else:
                await _maybe_await(fn(udid, command, orientation=orientation))

    async def launch_app(
        self, udid, bundle_id, control_epoch=None, block_sensitive_apps=None, operator_input=False,
        protected_apps=None
    ):
        udid = validate_udid(udid)
        effective_block = (
            self.block_sensitive_apps
            if block_sensitive_apps is None
            else bool(block_sensitive_apps)
        )
        if is_blocked_for_agents(bundle_id, effective_block, protected_apps):
            raise BridgeError(403, "blocked_bundle", "App is blocked")
        self._check_control_epoch(udid, control_epoch)
        check = lambda: self._check_control_epoch(udid, control_epoch)
        async with self.lock_for(udid):
            check()
            await self._enforce_sidecar_foreground_guard(
                udid, block_sensitive_apps=effective_block, operator_input=operator_input,
                protected_apps=protected_apps
            )
            check()
            fn = self.transport_adapter.launch_app
            sig = inspect.signature(fn)
            kwargs = {}
            if "revocation_check" in sig.parameters:
                kwargs["revocation_check"] = check
            if "block_sensitive_apps" in sig.parameters:
                kwargs["block_sensitive_apps"] = effective_block
            if "protected_apps" in sig.parameters:
                kwargs["protected_apps"] = protected_apps
            await _maybe_await(fn(udid, bundle_id, **kwargs))

    async def release_hid(self, udid):
        udid = validate_udid(udid)
        async with self.lock_for(udid):
            await _maybe_await(self.transport_adapter.release_hid(udid))

    async def stop_media_stream(self, udid, stop_all=True):
        udid = validate_udid(udid)
        async with self.lock_for(udid):
            await _maybe_await(self.transport_adapter.release_hid(udid))
            await _maybe_await(self.transport_adapter.stop_media_stream(udid, stop_all=stop_all))

    async def iter_stream_frames(self, udid, stream_fmt="hvcc", rtp_source=None):
        udid = validate_udid(udid)
        async for frame in self.transport_adapter.iter_stream_frames(
            udid, stream_fmt=stream_fmt, rtp_source=rtp_source
        ):
            yield frame

    async def close_tunnel(self, udid):
        udid = validate_udid(udid)
        async with self.lock_for(udid):
            tunnel = self.tunnels.pop(udid, None)
            if tunnel is not None:
                await asyncio.wait_for(tunnel.aclose(), timeout=5)
            await _maybe_await(self.transport_adapter.close_tunnel(udid))

    async def set_keep_awake(self, udid, enabled):
        udid = validate_udid(udid)
        adapter = self.transport_adapter
        if not hasattr(adapter, "start_keep_awake"):
            return {"ok": True, "active": False, "powerAssertion": False, "heartbeat": False}
        async with self.lock_for(udid):
            if enabled:
                return await adapter.start_keep_awake(udid)
            return await adapter.stop_keep_awake(udid)

    async def note_device_failure(self, udid, exc, background=False):
        """Invalidate the cached RSD when a device call failed because its tunnel dropped.

        `background=True` schedules it instead (callers inside a stream must not wait on the
        teardown of the stream they are running in)."""
        if udid is None or not looks_like_transport_failure(exc):
            return
        invalidate = getattr(self.transport_adapter, "invalidate_rsd", None)
        if invalidate is None:
            return

        async def _run():
            with contextlib.suppress(Exception):
                async with self.lock_for(udid):
                    await asyncio.wait_for(invalidate(udid), timeout=10)

        if background:
            task = asyncio.ensure_future(_run())
            self._background.add(task)
            task.add_done_callback(self._background.discard)
            return
        await _run()

    async def shutdown(self):
        failures = []
        udids = set(self.tunnels) | set(self.locks)
        for udid in list(udids):
            try:
                await self.stop_media_stream(udid, stop_all=True)
            except Exception:
                pass
            try:
                await self.close_tunnel(udid)
            except Exception:
                failures.append(udid)
        if failures:
            raise RuntimeError("device shutdown failed")


def _ws_accept_key(key):
    digest = hashlib.sha1((key.strip() + _WS_GUID).encode("ascii")).digest()
    return base64.b64encode(digest).decode("ascii")


async def _ws_write_frame(writer, opcode, payload=b""):
    header = bytearray([0x80 | (opcode & 0x0F)])
    n = len(payload)
    if n < 126:
        header.append(n)
    elif n < 65536:
        header.append(126)
        header.extend(struct.pack("!H", n))
    else:
        header.append(127)
        header.extend(struct.pack("!Q", n))
    writer.write(bytes(header) + payload)
    await writer.drain()


async def _ws_read_frame(reader, max_bytes=1024 * 1024):
    head = await reader.readexactly(2)
    opcode = head[0] & 0x0F
    masked = bool(head[1] & 0x80)
    if not masked:
        raise ValueError("unmasked client websocket frame")
    length = head[1] & 0x7F
    if length == 126:
        length = struct.unpack("!H", await reader.readexactly(2))[0]
    elif length == 127:
        length = struct.unpack("!Q", await reader.readexactly(8))[0]
    if length > max_bytes:
        raise ValueError("websocket frame too large")
    mask = await reader.readexactly(4)
    raw = bytearray(await reader.readexactly(length))
    for i in range(length):
        raw[i] ^= mask[i & 3]
    return opcode, bytes(raw)


class BridgeServer:
    MAX_HEADER = 16384
    MAX_BODY = 1024 * 1024

    def __init__(self, token, nonce, manager=None):
        if not token or not nonce or len(nonce.encode("utf-8")) > 1024:
            raise ValueError("invalid startup credentials")
        self.token = token.encode("utf-8")
        self.nonce = nonce
        self.manager = manager or DeviceBridgeManager()
        self.server = None
        self.stopped = asyncio.Event()

    async def start(self):
        self.server = await asyncio.start_server(self._client, "127.0.0.1", 0, limit=self.MAX_HEADER + 1)
        port = self.server.sockets[0].getsockname()[1]
        print(json.dumps({"v": 1, "ready": True, "port": port, "nonce": self.nonce}, separators=(",", ":")), flush=True)
        return port

    async def _response(self, writer, status, body, content_type="application/json"):
        reasons = {
            200: "OK", 400: "Bad Request", 401: "Unauthorized", 403: "Forbidden",
            404: "Not Found", 405: "Method Not Allowed", 409: "Conflict",
            413: "Content Too Large", 422: "Unprocessable Entity",
            501: "Not Implemented", 502: "Bad Gateway", 503: "Service Unavailable",
        }
        if not isinstance(body, bytes):
            body = json.dumps(body, separators=(",", ":")).encode()
        header = (
            f"HTTP/1.1 {status} {reasons.get(status, 'Error')}\r\n"
            f"Content-Type: {content_type}\r\n"
            f"Content-Length: {len(body)}\r\n"
            f"Cache-Control: no-store\r\n"
            f"Connection: close\r\n\r\n"
        ).encode("ascii")
        writer.write(header + body)
        await writer.drain()

    async def _handle_ws(self, reader, writer, headers, udid, action, query_map):
        ws_key = headers.get("sec-websocket-key", "")
        if not ws_key or headers.get("upgrade", "").lower() != "websocket":
            await self._response(writer, 400, {"code": "invalid_ws_upgrade"})
            return
        accept = _ws_accept_key(ws_key)
        handshake = (
            "HTTP/1.1 101 Switching Protocols\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Accept: {accept}\r\n\r\n"
        ).encode("ascii")
        writer.write(handshake)
        await writer.drain()
        if action == "stream.hevc":
            raw_fmt = query_map.get("format")
            adapter = self.manager.transport_adapter
            write_lock = asyncio.Lock()
            client_closed = asyncio.Event()

            async def _safe_ws_write(opcode, payload=b""):
                async with write_lock:
                    await _ws_write_frame(writer, opcode, payload)

            async def _stream_loop():
                stream_fmt = normalize_stream_format(raw_fmt)
                gen = adapter.iter_stream_frames(udid, stream_fmt)
                try:
                    while True:
                        try:
                            frame = await gen.__anext__()
                        except StopAsyncIteration:
                            break
                        except Exception as exc:
                            # Only the device side can invalidate the RSD: a failed write to
                            # this viewer's socket must not cut off other viewers or keep-awake.
                            if not client_closed.is_set():
                                await self.manager.note_device_failure(udid, exc, background=True)
                            raise
                        await _safe_ws_write(0x02, frame)
                finally:
                    with contextlib.suppress(Exception):
                        await gen.aclose()

            stream_task = asyncio.create_task(_stream_loop())

            async def _close_watch():
                try:
                    while True:
                        opcode, payload = await _ws_read_frame(reader)
                        if opcode == 0x08:
                            client_closed.set()
                            with contextlib.suppress(ConnectionError, OSError):
                                await _safe_ws_write(0x08, struct.pack("!H", 1000))
                            break
                        if opcode == 0x09:
                            with contextlib.suppress(ConnectionError, OSError):
                                await _safe_ws_write(0x0A, payload[:125])
                except (asyncio.IncompleteReadError, ConnectionError, OSError, ValueError):
                    client_closed.set()
                finally:
                    if not stream_task.done():
                        stream_task.cancel()

            watch_task = asyncio.create_task(_close_watch())
            try:
                await stream_task
            except asyncio.CancelledError:
                if not client_closed.is_set():
                    raise
            except BridgeError as exc:
                if not client_closed.is_set():
                    with contextlib.suppress(ConnectionError, OSError):
                        await _safe_ws_write(
                            0x01,
                            json.dumps({"ok": False, "code": exc.code, "message": exc.message}).encode(),
                        )
            except (ConnectionError, OSError):
                client_closed.set()
            except Exception:
                if not client_closed.is_set():
                    with contextlib.suppress(ConnectionError, OSError):
                        await _safe_ws_write(
                            0x01,
                            json.dumps({"ok": False, "code": "upstream_error", "message": "Stream failed"}).encode(),
                        )
            finally:
                if not watch_task.done():
                    watch_task.cancel()
                with contextlib.suppress(asyncio.CancelledError, Exception):
                    await watch_task
                if not stream_task.done():
                    stream_task.cancel()
                with contextlib.suppress(asyncio.CancelledError, Exception):
                    await stream_task
            if not client_closed.is_set():
                with contextlib.suppress(ConnectionError, OSError):
                    await _safe_ws_write(0x08, struct.pack("!H", 1000))
        elif action == "input":
            while True:
                try:
                    opcode, payload = await _ws_read_frame(reader)
                except (asyncio.IncompleteReadError, ConnectionError, OSError):
                    break
                if opcode == 0x08:
                    await _ws_write_frame(writer, 0x08, struct.pack("!H", 1000))
                    break
                if opcode == 0x09:
                    await _ws_write_frame(writer, 0x0A, payload)
                    continue
                if opcode != 0x01:
                    continue
                try:
                    msg = json.loads(payload.decode("utf-8"))
                    cmd = msg.get("command", msg) if isinstance(msg, dict) else None
                    if not isinstance(cmd, dict):
                        raise BridgeError(400, "invalid_input", "Invalid input frame")
                    bundle = cmd.get("bundleId", cmd.get("bundle_id"))
                    epoch = msg.get("controlEpoch")
                    block_sensitive = msg.get("blockSensitiveApps")
                    if cmd.get("type") in ("launchApp", "launch_app"):
                        await self.manager.launch_app(
                            udid,
                            bundle,
                            control_epoch=epoch,
                            block_sensitive_apps=block_sensitive,
                            protected_apps=msg.get("protectedApps"),
                        )
                    else:
                        await self.manager.send_input(
                            udid,
                            cmd,
                            orientation=str(msg.get("orientation", "rot0")),
                            control_epoch=epoch,
                            block_sensitive_apps=block_sensitive,
                            protected_apps=msg.get("protectedApps"),
                        )
                    await _ws_write_frame(writer, 0x01, json.dumps({"ok": True}).encode())
                except BridgeError as exc:
                    await _ws_write_frame(writer, 0x01, json.dumps({"ok": False, "code": exc.code, "message": exc.message}).encode())
                except (ValueError, UnicodeError, json.JSONDecodeError):
                    await _ws_write_frame(writer, 0x01, json.dumps({"ok": False, "code": "invalid_input"}).encode())

    async def _client(self, reader, writer):
        sock = writer.get_extra_info("socket")
        if sock is not None:
            sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        shutdown = False
        device_udid = None
        try:
            raw = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 10)
            if len(raw) > self.MAX_HEADER:
                raise ValueError("header too large")
            lines = raw[:-4].decode("iso-8859-1").split("\r\n")
            method, target, version = lines[0].split(" ")
            if version != "HTTP/1.1" or not target.startswith("/") or target.startswith("//"):
                raise ValueError("invalid request")
            headers = {}
            for line in lines[1:]:
                name, value = line.split(":", 1)
                name = name.strip().lower()
                if not name or name in headers or line[0] in " \t":
                    raise ValueError("invalid or duplicate header")
                headers[name] = value.strip()
            parsed = urlsplit(target)
            query = parse_qsl(parsed.query, keep_blank_values=True)
            query_map = {k: v for k, v in query}
            authorization = headers.get("authorization", "").encode("utf-8")
            valid = hmac.compare_digest(authorization, b"Bearer " + self.token)
            if not valid or any(k.lower() in ("token", "access_token", "authorization") for k, _ in query):
                await self._response(writer, 401, {"code": "unauthorized"})
                return
            path = parsed.path
            if method == "GET" and headers.get("upgrade", "").lower() == "websocket":
                match = re.fullmatch(r"/devices/([^/]+)/(stream\.hevc|input)", path)
                if not match:
                    await self._response(writer, 404, {"code": "not_found"})
                    return
                udid = validate_udid(unquote(match.group(1)))
                await self.manager.follow_wifi_headers(udid, headers)
                await self._handle_ws(reader, writer, headers, udid, match.group(2), query_map)
                return
            if "transfer-encoding" in headers:
                raise ValueError("transfer encoding not supported")
            length_text = headers.get("content-length", "0")
            if not length_text.isascii() or not length_text.isdigit():
                raise ValueError("invalid content length")
            length = int(length_text)
            if length > self.MAX_BODY:
                await self._response(writer, 413, {"code": "body_too_large"})
                return
            body = await asyncio.wait_for(reader.readexactly(length), 10) if length else b""
            if method == "GET" and path == "/healthz":
                await self._response(writer, 200, {"ok": True, "v": 1})
            elif method == "GET" and path == "/devices":
                devices = await self.manager.list_devices()
                await self._response(writer, 200, {"devices": devices})
            elif method == "POST" and path == "/internal/config":
                cfg_payload = json.loads(body or b"{}")
                if not isinstance(cfg_payload, dict):
                    raise ValueError("invalid config body")
                if "blockSensitiveApps" in cfg_payload:
                    self.manager.set_block_sensitive_apps(bool(cfg_payload["blockSensitiveApps"]))
                await self._response(
                    writer,
                    200,
                    {"ok": True, "blockSensitiveApps": self.manager.block_sensitive_apps},
                )
            elif method == "POST" and path == "/internal/shutdown":
                await self.manager.shutdown()
                await self._response(writer, 200, {"ok": True})
                shutdown = True
            else:
                match = re.fullmatch(r"/devices/([^/]+)/([^/]+)", path)
                if not match:
                    await self._response(writer, 404, {"code": "not_found"})
                    return
                udid = validate_udid(unquote(match.group(1)))
                device_udid = udid
                action = match.group(2)
                # A revocation carries no address, and must not wait for a tunnel to close.
                if action not in ("pair-wifi", "revoke-control"):
                    await self.manager.follow_wifi_headers(udid, headers)
                payload = json.loads(body or b"{}") if method == "POST" else {}
                if not isinstance(payload, dict):
                    raise ValueError("invalid request body")
                if method == "GET" and action == "foreground":
                    await self._response(writer, 200, await self.manager.foreground_state(udid))
                elif method == "GET" and action == "screenshot":
                    png = await self.manager.screenshot_png(udid)
                    await self._response(writer, 200, png, content_type="image/png")
                elif method == "POST" and action == "observe":
                    await self._response(writer, 200, await self.manager.observe(udid, payload))
                elif method == "POST" and action == "wait-stable":
                    await self._response(writer, 200, await self.manager.wait_stable(udid, payload))
                elif method == "POST" and action == "wait-auth":
                    await self._response(writer, 200, await self.manager.wait_auth(udid, payload))
                elif method == "GET" and action == "apps":
                    await self._response(writer, 200, {"apps": await self.manager.list_apps(udid)})
                elif method == "GET" and action == "icons":
                    await self._response(writer, 200, await self.manager.springboard_icons(udid))
                elif method == "GET" and action == "ax":
                    include_frames = query_map.get("axIncludeFrames", "").strip().lower() in (
                        "1",
                        "true",
                        "yes",
                    )
                    await self._response(
                        writer,
                        200,
                        {"elements": await self.manager.ax_elements(udid, ax_include_frames=include_frames)},
                    )
                elif method == "POST" and action == "pair-wifi":
                    wifi_host = payload.get("wifiHost", payload.get("wifi_host"))
                    await self._response(writer, 200, await self.manager.pair_wifi(
                        udid,
                        wifi_host=wifi_host,
                        tailnet=payload.get("tailnet") is True,
                        renew_trust=payload.get("renewTrust") is True,
                    ))
                elif method == "POST" and action == "revoke-control":
                    epoch = int(payload.get("controlEpoch", 0))
                    recorded = self.manager.revoke_control(udid, epoch)
                    await self._response(writer, 200, {"ok": True, "controlEpoch": recorded})
                elif method == "POST" and action == "launch":
                    bundle = payload.get("bundleId", payload.get("bundle_id"))
                    await self.manager.launch_app(
                        udid,
                        bundle,
                        control_epoch=payload.get("controlEpoch"),
                        block_sensitive_apps=payload.get("blockSensitiveApps"),
                        protected_apps=payload.get("protectedApps"),
                        operator_input=payload.get("operatorInput") is True,
                    )
                    await self._response(writer, 200, {"ok": True})
                elif method == "POST" and action == "input":
                    cmd = payload.get("command", payload)
                    if not isinstance(cmd, dict):
                        raise ValueError("invalid command")
                    epoch = payload.get("controlEpoch")
                    block_sensitive = payload.get("blockSensitiveApps")
                    if cmd.get("type") in ("launchApp", "launch_app"):
                        await self.manager.launch_app(
                            udid,
                            cmd.get("bundleId", cmd.get("bundle_id")),
                            control_epoch=epoch,
                            block_sensitive_apps=block_sensitive,
                            protected_apps=payload.get("protectedApps"),
                        )
                    else:
                        await self.manager.send_input(
                            udid,
                            cmd,
                            orientation=str(payload.get("orientation", "rot0")),
                            operator_input=payload.get("operatorInput") is True,
                            control_epoch=epoch,
                            block_sensitive_apps=block_sensitive,
                            protected_apps=payload.get("protectedApps"),
                        )
                    await self._response(writer, 200, {"ok": True})
                elif method == "POST" and action == "release-hid":
                    await self.manager.release_hid(udid)
                    await self._response(writer, 200, {"ok": True})
                elif method == "POST" and action == "stop-media-stream":
                    await self.manager.stop_media_stream(udid, stop_all=bool(payload.get("stopAll", True)))
                    await self._response(writer, 200, {"ok": True})
                elif method == "POST" and action == "close-tunnel":
                    await self.manager.close_tunnel(udid)
                    await self._response(writer, 200, {"ok": True})
                elif method == "POST" and action == "keep-awake":
                    enabled = payload.get("enabled")
                    if not isinstance(enabled, bool):
                        raise ValueError("enabled must be a boolean")
                    await self._response(writer, 200, await self.manager.set_keep_awake(udid, enabled))
                else:
                    await self._response(writer, 404, {"code": "not_found"})
        except BridgeError as exc:
            try:
                await self._response(writer, exc.status, {"code": exc.code, "message": exc.message})
            except (ConnectionError, OSError):
                pass
            await self.manager.note_device_failure(device_udid, exc)
        except (ValueError, UnicodeError, json.JSONDecodeError, asyncio.IncompleteReadError,
                asyncio.LimitOverrunError, asyncio.TimeoutError):
            try:
                await self._response(writer, 400, {"code": "invalid_request"})
            except (ConnectionError, OSError):
                pass
        except (ConnectionError, OSError):
            pass
        except Exception:
            try:
                await self._response(writer, 502, {"code": "upstream_error", "message": "Internal bridge error"})
            except (ConnectionError, OSError):
                pass
            await self.manager.note_device_failure(device_udid, sys.exc_info()[1])
        finally:
            writer.close()
            try:
                await writer.wait_closed()
            except (ConnectionError, OSError):
                pass
            if shutdown:
                self.server.close()
                self.stopped.set()


async def _serve_main():
    with open(os.environ['GOAT_PHYSICAL_IOS_TOKEN_FILE'], 'r', encoding='utf-8') as token_file:
        token = token_file.read(4097)
    if len(token) > 4096:
        raise ValueError('token too large')
    token = token.rstrip('\r\n')
    server = BridgeServer(token, os.environ['GOAT_PHYSICAL_IOS_READY_NONCE'])
    await server.start()
    await server.stopped.wait()
    await server.server.wait_closed()


if __name__ == '__main__':
    if sys.platform == 'win32' and sys.version_info >= (3, 12):
        asyncio.run(_serve_main(), loop_factory=asyncio.SelectorEventLoop)
    else:
        asyncio.run(_serve_main())

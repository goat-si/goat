"""Physical iOS bridge protocol primitives and loopback server."""
import asyncio
import inspect
import math
import re
import struct

DISPLAYSERVICE_NAL_TRAILER = bytes.fromhex("04f00ac0000003000004ec0ab003")
MAX_AU_BYTES = 8 * 1024 * 1024
DEFAULT_BLOCKED_BUNDLE_PREFIXES = (
    "com.apple.passbook", "com.apple.wallet", "com.apple.passwords", "com.chase",
    "com.citi", "com.capitalone", "com.squareup.cash", "com.robinhood",
    "com.revolut", "com.wise", "com.kakaopay", "com.viva.republica.toss",
    "com.shinhan", "com.kbstar", "com.wooribank", "com.hanabank", "com.okta",
    "com.duosecurity", "com.1password", "com.bitwarden", "io.metamask",
    "com.ledger", "com.bankofamerica", "com.wellsfargo", "com.paypal",
    "com.venmo", "com.coinbase", "com.binance", "com.google.authenticator",
    "com.microsoft.azureauthenticator", "com.agilebits.onepassword",
)
_BUNDLE = re.compile(r"[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\Z", re.ASCII)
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


def select_text_input_strategy(value):
    return "ascii_hid" if value.isascii() else "pasteboard_cmd_v"


def transform_hid_point(sx, sy, rotation):
    if not all(isinstance(v, (int, float)) and math.isfinite(v) and 0 <= v <= 1 for v in (sx, sy)):
        raise ValueError("invalid normalized point")
    rotations = {"rot0": (sx, sy), "rot90": (sy, 1 - sx),
                 "rot180": (1 - sx, 1 - sy), "rot270": (1 - sy, sx)}
    if rotation not in rotations:
        raise ValueError("invalid rotation")
    return rotations[rotation]


def ensure_live_video_ios_version(version):
    if not isinstance(version, str) or not re.fullmatch(r"[0-9]+(?:\.[0-9]+)*", version, re.ASCII):
        raise ValueError("invalid iOS version")
    if int(version.split(".")[0]) < 27:
        raise ValueError("Live video requires iOS/iPadOS 27.0 or newer (26.x emits 0 frames)")


async def _maybe_await(value):
    return await value if inspect.isawaitable(value) else value


async def capture_ax_with_visuals(service, capture, ax_include_frames=False):
    if not ax_include_frames:
        return await _maybe_await(capture())
    try:
        await _maybe_await(service.set_show_visuals(True))
        return await _maybe_await(capture())
    finally:
        await _maybe_await(service.set_show_visuals(False))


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
        self.parameter_sets = {}

    def _lose(self):
        self.corrupt = True
        self.needs_pli = True
        self.nals = []
        self.size = 0
        self.fu = None

    def _add(self, nal):
        kind = _nal_type(nal)
        self.size += len(nal)
        if self.size > MAX_AU_BYTES:
            raise ValueError("access unit too large")
        self.nals.append(nal)
        if kind in (32, 33, 34):
            self.parameter_sets[kind] = nal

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
        if self.timestamp is not None and p["timestamp"] != self.timestamp:
            if self.nals or self.fu or self.corrupt:
                self.needs_pli = True
            self.nals, self.size, self.fu, self.corrupt = [], 0, None, False
        self.timestamp = p["timestamp"]
        if self.sequence is not None and p["sequence"] != ((self.sequence + 1) & 0xffff):
            self._lose()
        self.sequence = p["sequence"]
        data = p["payload"]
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
                        member = data[pos:pos + length]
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
                self.nals, self.size, self.corrupt = [], 0, False
                self.timestamp = None
                return result
            return None
        except ValueError:
            self._lose()
            raise


def build_hvcc_config(vps, sps, pps):
    """Construct hvcC from SPS profile_tier_level (single-layer streams)."""
    for kind, nal in ((32, vps), (33, sps), (34, pps)):
        if _nal_type(nal) != kind or len(nal) > 65535:
            raise ValueError("invalid HEVC parameter set")
    # profile_tier_level follows the first SPS byte after the NAL header.
    rbsp = bytearray()
    zeros = 0
    for byte in sps[2:]:
        if zeros >= 2 and byte == 3:
            zeros = 0
            continue
        rbsp.append(byte)
        zeros = zeros + 1 if byte == 0 else 0
    if len(rbsp) < 13:
        raise ValueError("truncated SPS profile_tier_level")
    max_sub_layers = (rbsp[0] >> 1) & 7
    temporal_nested = rbsp[0] & 1
    config = bytearray(b"\x01" + bytes(rbsp[1:13]))
    config.extend(b"\xf0\x00\xfc\xfc\xf8\xf8\x00\x00")
    config.append(((max_sub_layers + 1) << 3) | (temporal_nested << 2) | 3)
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
_LAN_DIAGNOSTIC = ('iOS kernel requires same-LAN/router or USB for CoreDevice RemotePairing; '
                   'connect from a LAN-local GOAT 2 host and access remotely via Pen 2 mesh')


def validate_lan_wifi_host(host):
    if not isinstance(host, str) or '%' in host:
        raise ValueError(_LAN_DIAGNOSTIC)
    try:
        address = ipaddress.ip_address(host)
    except ValueError:
        raise ValueError(_LAN_DIAGNOSTIC) from None
    if not any(address.version == network.version and address in network for network in _LAN_NETWORKS):
        raise ValueError(_LAN_DIAGNOSTIC)
    return host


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
_IRAP_NAL_TYPES = frozenset((16, 17, 18, 19, 20, 21))
_NAMED_BUTTONS = {
    "home": (0x0C, 0x40, 0.05),
    "lock": (0x0C, 0x30, 0.05),
    "volume-up": (0x0C, 0xE9, 0.05),
    "volume-down": (0x0C, 0xEA, 0.05),
    "mute": (0x0C, 0xE2, 0.05),
    "siri": (0x0C, 0xCF, 1.0),
}


class BridgeError(Exception):
    def __init__(self, status, code, message):
        super().__init__(message)
        self.status = status
        self.code = code
        self.message = message


def annexb_nals(nals, parameter_sets=None, emitted_irap_ts=None, timestamp=None):
    """Format NALUs as Annex-B, prepending cached VPS/SPS/PPS at most once per IRAP picture."""
    has_irap = any(_nal_type(n) in _IRAP_NAL_TYPES for n in nals)
    out = bytearray()
    has_param_sets = False
    if has_irap and parameter_sets and (timestamp is None or emitted_irap_ts != timestamp):
        if all(k in parameter_sets for k in (32, 33, 34)):
            for k in (32, 33, 34):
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
        cx = float(bbox.get("x", 0.0)) + float(bbox.get("width", 0.0)) / 2.0
        cy = float(bbox.get("y", 0.0)) + float(bbox.get("height", 0.0)) / 2.0
        label = str(ax.get("label") or ax.get("text") or "")
        matched_idx = None
        for idx, ocr in enumerate(ocr_items or []):
            if idx in used_ocr:
                continue
            ocx, ocy = ocr["center"]
            if abs(ocx - cx) <= 0.06 and abs(ocy - cy) <= 0.06:
                matched_idx = idx
                break
        if matched_idx is not None:
            used_ocr.add(matched_idx)
            ocr = ocr_items[matched_idx]
            merged.append({
                "label": label or ocr["label"],
                "text": ocr["text"],
                "role": ax.get("role") or "element",
                "bbox": bbox if bbox.get("width", 0.0) > 0 else ocr["bbox"],
                "center": [cx, cy] if bbox.get("width", 0.0) > 0 else ocr["center"],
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


def encode_mjpeg_frame_from_hevc(hevc_bytes):
    """Optional PyAV HEVC->JPEG transcode when client explicitly requests `?format=mjpeg`."""
    try:
        import av
    except ImportError as exc:
        raise BridgeError(501, "mjpeg_unavailable", "PyAV (av) is not installed for MJPEG fallback") from exc
    codec = av.CodecContext.create("hevc", "r")
    packets = codec.parse(hevc_bytes)
    for pkt in packets:
        for frame in codec.decode(pkt):
            img = frame.to_image()
            buf = io.BytesIO()
            img.save(buf, format="JPEG", quality=80)
            return buf.getvalue()
    return None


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


def classify_foreground_snapshot(lock_state, ax_elements):
    """Fail-closed foreground, lock, and incoming-call classifier.

    - `lock_state` MUST explicitly confirm unlocked (`"Unlocked"` or `False`);
      missing/unknown/ambiguous lock state fails closed (`locked=True`).
    - Scans ALL accessibility elements (never trusts only the first element):
      * any `com.apple.InCallService` or incoming-call marker sets `incomingCallDetected=True`;
      * any lockscreen bundle sets `locked=True`;
      * any blocked bundle anywhere in `ax_elements` wins over unrelated allowed elements;
      * multiple distinct non-SpringBoard bundles fail closed (`bundleId=None`).
    """
    if isinstance(lock_state, bool):
        locked = lock_state
    elif isinstance(lock_state, str):
        locked = lock_state.strip().lower() != "unlocked"
    else:
        locked = True

    incoming_call = False
    top_banner = False
    observed_bundles = []
    blocked_bundle = None

    for elem in ax_elements or ():
        bid = getattr(elem, "bundle_id", None) or (elem.get("bundleId") if isinstance(elem, dict) else None)
        if bid:
            bid_str = str(bid).strip()
            bid_low = bid_str.lower()
            if bid_low == "com.apple.incallservice":
                incoming_call = True
            if bid_low in _LOCKSCREEN_BUNDLES:
                locked = True
            if is_bundle_blocked(bid_str):
                blocked_bundle = bid_str
            if bid_low != "com.apple.springboard" and bid_str not in observed_bundles:
                observed_bundles.append(bid_str)
        label = str(getattr(elem, "label", "") or (elem.get("label", "") if isinstance(elem, dict) else "")).lower()
        ident = str(getattr(elem, "identifier", "") or (elem.get("identifier", "") if isinstance(elem, dict) else "")).lower()
        if any(m in label or m in ident for m in _INCALL_MARKERS):
            incoming_call = True
        if "notification" in ident or "banner" in ident or "notification" in label:
            top_banner = True

    if blocked_bundle is not None:
        foreground_bundle = blocked_bundle
    elif len(observed_bundles) == 1:
        foreground_bundle = observed_bundles[0]
    else:
        # Zero bundles OR multiple conflicting app bundles -> fail closed (foreground_unknown).
        foreground_bundle = None

    return {
        "bundleId": foreground_bundle,
        "locked": locked,
        "incomingCallDetected": incoming_call,
        "topBannerDetected": top_banner,
    }


class CoreDeviceTransportAdapter:
    """Lazy pymobiledevice3 v11.69.1 CoreDevice/RSD transport adapter (no root).

    Supports both USB (`CoreDeviceProxy` / `pmd-pytcp`) and LAN Wi-Fi
    (`RemotePairingTunnelService` via explicit `wifi_host`, never requiring a
    local Wi-Fi NIC so Ethernet-connected LAN hosts work seamlessly).
    """

    def __init__(self):
        self._tunnels = {}
        self._rsds = {}
        self._rsd_hosts = {}
        self._display_svcs = {}
        self._hid_svcs = {}
        self._wifi_hosts = {}

    def set_wifi_host(self, udid, wifi_host):
        udid = validate_udid(udid)
        validated = validate_lan_wifi_host(wifi_host)
        self._wifi_hosts[udid] = validated
        return validated

    def wifi_host_for(self, udid):
        return self._wifi_hosts.get(validate_udid(udid))

    def _require_pmd3(self):
        if importlib.util.find_spec("pymobiledevice3") is None:
            raise BridgeError(
                503,
                "sidecar_unavailable",
                "pymobiledevice3 is not installed in this environment",
            )

    def _is_9022_error(self, exc):
        try:
            from pymobiledevice3.remote.core_device.display_service import is_media_in_use_error
            if is_media_in_use_error(exc):
                return True
        except ImportError:
            pass
        return "9022" in str(exc)

    async def _ensure_rsd(self, udid, wifi_host=None):
        self._require_pmd3()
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
            from pymobiledevice3.remote.tunnel_service import (
                CoreDeviceTunnelProxy,
                create_core_device_tunnel_service_using_remotepairing,
            )
        except ImportError as exc:
            raise BridgeError(503, "sidecar_unavailable", "pymobiledevice3 CoreDevice modules unavailable") from exc

        tunnel_ctx = None
        if effective_host is not None:
            try:
                tunnel_svc = await create_core_device_tunnel_service_using_remotepairing(
                    effective_host, udid=udid
                )
                tunnel_ctx = tunnel_svc.start_tunnel()
            except Exception as exc:
                raise BridgeError(
                    502,
                    "upstream_error",
                    f"{_LAN_DIAGNOSTIC}",
                ) from exc
        else:
            lockdown = create_using_usbmux(serial=udid)
            proxy = CoreDeviceTunnelProxy(lockdown)
            tunnel_ctx = proxy.start_tunnel()
        tunnel = await tunnel_ctx.__aenter__()
        rsd = RemoteServiceDiscoveryService((tunnel.address, tunnel.port))
        await rsd.connect()
        self._tunnels[udid] = (tunnel_ctx, tunnel)
        self._rsds[udid] = rsd
        self._rsd_hosts[udid] = effective_host
        return rsd

    async def list_devices(self):
        self._require_pmd3()
        from pymobiledevice3.usbmux import list_devices as usbmux_list_devices
        from pymobiledevice3.lockdown import create_using_usbmux
        devices = []
        for mux in usbmux_list_devices():
            serial = getattr(mux, "serial", "")
            try:
                udid = validate_udid(serial)
            except ValueError:
                continue
            try:
                ld = create_using_usbmux(serial=serial)
                vals = ld.all_values
            except Exception:
                vals = {}
            product_type = str(vals.get("ProductType") or "iPhone")
            device_class = "ipad" if product_type.startswith("iPad") else "iphone"
            scale = 2.0 if device_class == "ipad" else 3.0
            devices.append({
                "udid": udid,
                "name": str(vals.get("DeviceName") or udid),
                "productType": product_type,
                "deviceClass": device_class,
                "iosVersion": str(vals.get("ProductVersion") or "0.0"),
                "transport": "wifi" if getattr(mux, "is_network", False) else "usb",
                "pairedWifi": bool(vals.get("EnableWifiDebugging", False)),
                "locked": bool(vals.get("PasswordProtected", False)),
                "paused": False,
                "allowControl": False,
                "orientation": "portrait",
                "scaleFactor": scale,
                "scaleFactorEstimated": True,
            })
        return devices

    async def foreground_state(self, udid):
        """Authoritative fail-closed foreground, lock, and incoming-call inspection.

        Queries authoritative lock status (`LockState` / `DeviceIsLocked`, NOT
        `PasswordProtected`) and scans all accessibility elements via
        `classify_foreground_snapshot`. Unknown lock state, ambiguous multi-app
        AX trees, or missing bundle IDs all fail closed.
        """
        rsd = await self._ensure_rsd(udid)
        try:
            from pymobiledevice3.lockdown import create_using_usbmux
            from pymobiledevice3.services.accessibilityaudit import AccessibilityAudit

            lock_state = None
            try:
                ld = create_using_usbmux(serial=udid)
                lock_state = ld.get_value(key="LockState")
                if lock_state is None:
                    lock_state = ld.get_value(key="DeviceIsLocked")
            except Exception:
                lock_state = None

            audit = AccessibilityAudit(rsd)
            elements = list(audit.iter_elements())
            return classify_foreground_snapshot(lock_state, elements)
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to query foreground state") from exc

    async def screenshot_png(self, udid):
        rsd = await self._ensure_rsd(udid)
        try:
            from pymobiledevice3.services.screenshot import ScreenshotService
            svc = ScreenshotService(rsd)
            return bytes(svc.take_screenshot())
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to capture screenshot") from exc

    async def ax_elements(self, udid, ax_include_frames=False):
        rsd = await self._ensure_rsd(udid)
        try:
            from pymobiledevice3.services.accessibilityaudit import AccessibilityAudit
            audit = AccessibilityAudit(rsd)

            def _collect():
                out = []
                for elem in audit.iter_elements():
                    if isinstance(elem, dict):
                        out.append(elem)
                    else:
                        out.append({
                            "label": str(getattr(elem, "label", "")),
                            "text": getattr(elem, "value", None),
                            "role": str(getattr(elem, "type", "element")),
                            "bbox": {"x": 0.0, "y": 0.0, "width": 0.0, "height": 0.0},
                        })
                return out

            return await capture_ax_with_visuals(audit, _collect, ax_include_frames=ax_include_frames)
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to query accessibility elements") from exc

    async def list_apps(self, udid):
        self._require_pmd3()
        try:
            from pymobiledevice3.lockdown import create_using_usbmux
            from pymobiledevice3.services.installation_proxy import InstallationProxyService
            ld = create_using_usbmux(serial=udid)
            raw = InstallationProxyService(ld).get_apps()
            apps = []
            for bid, meta in raw.items():
                apps.append({
                    "bundleId": str(bid),
                    "name": str(meta.get("CFBundleDisplayName") or meta.get("CFBundleName") or bid),
                    "version": meta.get("CFBundleShortVersionString"),
                    "blocked": is_bundle_blocked(str(bid)),
                })
            return apps
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to list installed apps") from exc

    async def springboard_icons(self, udid):
        self._require_pmd3()
        try:
            from pymobiledevice3.lockdown import create_using_usbmux
            from pymobiledevice3.services.springboard import SpringBoardServicesService
            ld = create_using_usbmux(serial=udid)
            state = SpringBoardServicesService(ld).get_icon_state()
            dock = state[0] if isinstance(state, list) and state else []
            pages = state[1:] if isinstance(state, list) and len(state) > 1 else []
            return {"pages": pages, "dock": dock}
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to read SpringBoard icons") from exc

    async def pair_wifi(self, udid, wifi_host=None):
        validated_host = None
        if wifi_host is not None:
            validated_host = self.set_wifi_host(udid, wifi_host)
        self._require_pmd3()
        try:
            from pymobiledevice3.lockdown import create_using_usbmux
            ld = create_using_usbmux(serial=udid)
            ld.enable_wifi_connections = True
            return {"udid": udid, "paired": True, "address": validated_host}
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to pair Wi-Fi over USB") from exc

    async def send_input(self, udid, command, orientation="rot0", revocation_check=None):
        rsd = await self._ensure_rsd(udid)
        if revocation_check is not None:
            revocation_check()
        ctype = command.get("type")
        if ctype in ("launchApp", "launch_app"):
            bundle_id = command.get("bundleId") or command.get("bundle_id")
            return await self.launch_app(udid, bundle_id, revocation_check=revocation_check)
        try:
            from pymobiledevice3.remote.core_device.hid_service import (
                HID_BUTTON_STATE_DOWN,
                HID_BUTTON_STATE_UP,
                IndigoHIDService,
            )
            hid = self._hid_svcs.get(udid)
            if hid is None:
                hid = IndigoHIDService(rsd)
                await hid.__aenter__()
                self._hid_svcs[udid] = hid
            if revocation_check is not None:
                revocation_check()
            if ctype == "tap":
                hx, hy = transform_hid_point(float(command["x"]), float(command["y"]), orientation)
                await hid.send_touch(hx, hy)
            elif ctype == "swipe":
                x1, y1 = transform_hid_point(float(command["x1"]), float(command["y1"]), orientation)
                x2, y2 = transform_hid_point(float(command["x2"]), float(command["y2"]), orientation)
                await hid.send_swipe(x1, y1, x2, y2, duration=max(0.05, float(command.get("durationMs", 250)) / 1000.0))
            elif ctype in ("typeText", "type_text"):
                text = str(command.get("text", ""))
                strategy = command.get("strategy") or select_text_input_strategy(text)
                if strategy == "pasteboard_cmd_v":
                    from pymobiledevice3.remote.core_device.pasteboard_service import (
                        PasteboardContent,
                        PasteboardService,
                        data_item,
                    )
                    async with PasteboardService(rsd) as pb:
                        if revocation_check is not None:
                            revocation_check()
                        await pb.set_pasteboard(PasteboardContent([data_item("public.utf8-plain-text", text.encode("utf-8"))]))
                    if revocation_check is not None:
                        revocation_check()
                    await hid.send_key("v", modifiers=["command"])
                else:
                    await hid.send_text(text)
            elif ctype in ("keyPress", "key_press"):
                await hid.send_key(str(command.get("key", "")), modifiers=list(command.get("modifiers") or []))
            elif ctype == "button":
                name = str(command.get("name", "")).lower()
                if name not in _NAMED_BUTTONS:
                    raise BridgeError(400, "invalid_input", "Unsupported hardware button")
                page, code, hold = _NAMED_BUTTONS[name]
                await hid.send_button(page, code, HID_BUTTON_STATE_DOWN)
                await asyncio.sleep(hold)
                await hid.send_button(page, code, HID_BUTTON_STATE_UP)
            else:
                raise BridgeError(400, "invalid_input", "Unsupported input command")
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to inject HID input") from exc

    async def launch_app(self, udid, bundle_id, revocation_check=None):
        if is_bundle_blocked(bundle_id):
            raise BridgeError(403, "blocked_bundle", "App is blocked")
        rsd = await self._ensure_rsd(udid)
        if revocation_check is not None:
            revocation_check()
        try:
            from pymobiledevice3.remote.core_device.app_service import AppServiceService
            async with AppServiceService(rsd) as apps:
                if revocation_check is not None:
                    revocation_check()
                await apps.launch_application(bundle_id)
        except BridgeError:
            raise
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to launch app") from exc

    async def release_hid(self, udid):
        hid = self._hid_svcs.pop(udid, None)
        if hid is not None:
            try:
                await asyncio.wait_for(hid.__aexit__(None, None, None), timeout=3)
            except Exception:
                pass

    async def stop_media_stream(self, udid, stop_all=True):
        rsd = self._rsds.get(udid)
        if rsd is None:
            return
        try:
            from pymobiledevice3.remote.core_device.display_service import DisplayService
            svc = self._display_svcs.pop(udid, None)
            if svc is not None:
                await svc.stop_media_stream(stop_all=stop_all)
                await svc.__aexit__(None, None, None)
            else:
                await DisplayService.stop_all_streams(rsd)
        except Exception as exc:
            raise BridgeError(502, "upstream_error", "Failed to stop media stream") from exc

    async def start_video_stream(self, udid, ios_version=None):
        if ios_version is not None:
            try:
                ensure_live_video_ios_version(ios_version)
            except ValueError as exc:
                raise BridgeError(422, "unsupported_ios_version", str(exc)) from exc
        rsd = await self._ensure_rsd(udid)
        try:
            from pymobiledevice3.remote.core_device.display_service import (
                DisplayService,
                require_video_stream_support,
            )
            require_video_stream_support(rsd)
            build_display_stream_options(None)
            svc = DisplayService(rsd)
            await svc.__aenter__()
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

        When `rtp_source` is None, binds an ephemeral IPv6 UDP socket, starts
        `DisplayService.start_video_stream(..., ltrp_enabled=False)`, runs a
        1 Hz RTCP RR + rate-limited PLI loop, and yields binary WebCodecs frames.
        """
        depacketizer = HevcRtpDepacketizer()
        rtcp_ctrl = RtcpFeedbackController(interval=1.0)
        emitted_irap_ts = None
        hvcc_sent = False

        def _encode_au(ts, nals):
            nonlocal emitted_irap_ts, hvcc_sent
            is_key = any(_nal_type(n) in _IRAP_NAL_TYPES for n in nals)
            ts_us = (int(ts) * 1_000_000) // 90_000
            if stream_fmt == "mjpeg":
                annexb, _, _, emitted_irap_ts = annexb_nals(
                    nals, depacketizer.parameter_sets, emitted_irap_ts, ts
                )
                return encode_mjpeg_frame_from_hevc(annexb)
            if stream_fmt == "annexb":
                payload, has_irap, has_ps, emitted_irap_ts = annexb_nals(
                    nals, depacketizer.parameter_sets, emitted_irap_ts, ts
                )
                flags = (_WEBCODECS_FLAG_KEYFRAME if has_irap else 0) | (
                    _WEBCODECS_FLAG_HAS_PARAM_SETS if has_ps else 0
                )
                return ghev_envelope(payload, ts_us, flags=flags)
            # Preferred hvcC + 4-byte BE length-prefixed NALUs for Chromium VideoToolbox
            flags = _WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED | (_WEBCODECS_FLAG_KEYFRAME if is_key else 0)
            out_prefix = b""
            if not hvcc_sent and all(k in depacketizer.parameter_sets for k in (32, 33, 34)):
                hvcc = build_hvcc_config(
                    depacketizer.parameter_sets[32],
                    depacketizer.parameter_sets[33],
                    depacketizer.parameter_sets[34],
                )
                out_prefix = struct.pack("!I", len(hvcc)) + hvcc
                flags |= _WEBCODECS_FLAG_HAS_PARAM_SETS
                hvcc_sent = True
            return ghev_envelope(out_prefix + length_prefixed_nals(nals), ts_us, flags=flags)

        if rtp_source is not None:
            async for pkt in rtp_source:
                try:
                    au = depacketizer.feed(pkt)
                except ValueError:
                    continue
                if au is not None:
                    frame = _encode_au(au[0], au[1])
                    if frame is not None:
                        yield frame
            return

        rsd = await self._ensure_rsd(udid)
        loop = asyncio.get_running_loop()
        queue = asyncio.Queue(maxsize=128)
        sender_addr = [None]
        local_ssrc = uuid.uuid4().int & 0xFFFFFFFF

        class _RtpProto(asyncio.DatagramProtocol):
            def datagram_received(self, data, addr):
                sender_addr[0] = addr
                if queue.full():
                    try:
                        queue.get_nowait()
                    except asyncio.QueueEmpty:
                        pass
                try:
                    queue.put_nowait(data)
                except asyncio.QueueFull:
                    pass

        tunnel_entry = self._tunnels.get(udid)
        local_ip = getattr(tunnel_entry[1], "client_address", "::") if tunnel_entry else "::"
        remote_ip = getattr(tunnel_entry[1], "address", "::1") if tunnel_entry else "::1"
        transport, _ = await loop.create_datagram_endpoint(
            _RtpProto, local_addr=(local_ip, 0), family=socket.AF_INET6
        )
        receiver_port = transport.get_extra_info("sockname")[1]
        rr_task = None
        try:
            svc = await self.start_video_stream(udid)
            await svc.start_video_stream(
                receiver_ip=local_ip,
                receiver_port=receiver_port,
                sender_ip=remote_ip,
                ltrp_enabled=False,
            )

            async def _rtcp_rr_loop():
                while True:
                    await asyncio.sleep(1.0)
                    if sender_addr[0] is not None:
                        rr = build_rtcp_rr(local_ssrc, depacketizer.ssrc)
                        transport.sendto(rr, sender_addr[0])

            rr_task = asyncio.create_task(_rtcp_rr_loop())
            while True:
                pkt = await queue.get()
                try:
                    au = depacketizer.feed(pkt)
                except ValueError:
                    au = None
                if depacketizer.needs_pli and sender_addr[0] is not None and depacketizer.ssrc is not None:
                    pli = rtcp_ctrl.pli(local_ssrc, depacketizer.ssrc)
                    if pli is not None:
                        transport.sendto(pli, sender_addr[0])
                        depacketizer.needs_pli = False
                if au is not None:
                    frame = _encode_au(au[0], au[1])
                    if frame is not None:
                        yield frame
        finally:
            if rr_task is not None:
                rr_task.cancel()
            transport.close()
            try:
                await self.stop_media_stream(udid, stop_all=True)
            except Exception:
                pass

    async def close_tunnel(self, udid):
        await self.release_hid(udid)
        self._rsd_hosts.pop(udid, None)
        rsd = self._rsds.pop(udid, None)
        if rsd is not None:
            try:
                await asyncio.wait_for(rsd.close(), timeout=5)
            except Exception:
                pass
        entry = self._tunnels.pop(udid, None)
        if entry is not None:
            tunnel_ctx, tunnel = entry
            try:
                if hasattr(tunnel, "aclose"):
                    await asyncio.wait_for(tunnel.aclose(), timeout=5)
                else:
                    await asyncio.wait_for(tunnel_ctx.__aexit__(None, None, None), timeout=5)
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
                ax_items = await _maybe_await(
                    self.transport_adapter.ax_elements(
                        udid,
                        ax_include_frames=bool(opts.get("axIncludeFrames", False)),
                    )
                )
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

    async def ax_elements(self, udid):
        udid = validate_udid(udid)
        return await _maybe_await(self.transport_adapter.ax_elements(udid, ax_include_frames=False))

    async def pair_wifi(self, udid, wifi_host=None):
        udid = validate_udid(udid)
        if wifi_host is not None:
            validate_lan_wifi_host(wifi_host)
        return await _maybe_await(self.transport_adapter.pair_wifi(udid, wifi_host=wifi_host))

    async def _enforce_sidecar_foreground_guard(self, udid):
        """Final fail-closed authorization check under the per-UDID sidecar lock."""
        fg = await _maybe_await(self.transport_adapter.foreground_state(udid))
        if not isinstance(fg, dict) or fg.get("locked") is not False:
            raise BridgeError(409, "device_locked", "Device is locked")
        if fg.get("incomingCallDetected"):
            raise BridgeError(409, "incoming_call_active", "Incoming call is active")
        bundle = fg.get("bundleId")
        if not bundle:
            raise BridgeError(409, "foreground_unknown", "Foreground app is unknown")
        if is_bundle_blocked(bundle):
            raise BridgeError(403, "blocked_bundle", "App is blocked")

    async def send_input(self, udid, command, orientation="rot0", control_epoch=None):
        udid = validate_udid(udid)
        self._check_control_epoch(udid, control_epoch)
        check = lambda: self._check_control_epoch(udid, control_epoch)
        async with self.lock_for(udid):
            check()
            await self._enforce_sidecar_foreground_guard(udid)
            check()
            fn = self.transport_adapter.send_input
            sig = inspect.signature(fn)
            if "revocation_check" in sig.parameters:
                await _maybe_await(fn(udid, command, orientation=orientation, revocation_check=check))
            else:
                await _maybe_await(fn(udid, command, orientation=orientation))

    async def launch_app(self, udid, bundle_id, control_epoch=None):
        udid = validate_udid(udid)
        if is_bundle_blocked(bundle_id):
            raise BridgeError(403, "blocked_bundle", "App is blocked")
        self._check_control_epoch(udid, control_epoch)
        check = lambda: self._check_control_epoch(udid, control_epoch)
        async with self.lock_for(udid):
            check()
            await self._enforce_sidecar_foreground_guard(udid)
            check()
            fn = self.transport_adapter.launch_app
            sig = inspect.signature(fn)
            if "revocation_check" in sig.parameters:
                await _maybe_await(fn(udid, bundle_id, revocation_check=check))
            else:
                await _maybe_await(fn(udid, bundle_id))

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
        """Stream live HEVC frames via UDP RTP -> RFC 7798 depacketizer -> GHEV/MJPEG.

        When `rtp_source` is None, binds an ephemeral IPv6 UDP socket, starts
        `DisplayService.start_video_stream(..., ltrp_enabled=False)`, runs a
        1 Hz RTCP RR + rate-limited PLI loop, and yields binary WebCodecs frames.
        """
        depacketizer = HevcRtpDepacketizer()
        rtcp_ctrl = RtcpFeedbackController(interval=1.0)
        emitted_irap_ts = None
        hvcc_sent = False

        def _encode_au(ts, nals):
            nonlocal emitted_irap_ts, hvcc_sent
            is_key = any(_nal_type(n) in _IRAP_NAL_TYPES for n in nals)
            ts_us = (int(ts) * 1_000_000) // 90_000
            if stream_fmt == "mjpeg":
                annexb, _, _, emitted_irap_ts = annexb_nals(
                    nals, depacketizer.parameter_sets, emitted_irap_ts, ts
                )
                return encode_mjpeg_frame_from_hevc(annexb)
            if stream_fmt == "annexb":
                payload, has_irap, has_ps, emitted_irap_ts = annexb_nals(
                    nals, depacketizer.parameter_sets, emitted_irap_ts, ts
                )
                flags = (_WEBCODECS_FLAG_KEYFRAME if has_irap else 0) | (
                    _WEBCODECS_FLAG_HAS_PARAM_SETS if has_ps else 0
                )
                return ghev_envelope(payload, ts_us, flags=flags)
            # Preferred hvcC + 4-byte BE length-prefixed NALUs for Chromium VideoToolbox
            flags = _WEBCODECS_FLAG_HVCC_LENGTH_PREFIXED | (_WEBCODECS_FLAG_KEYFRAME if is_key else 0)
            out_prefix = b""
            if not hvcc_sent and all(k in depacketizer.parameter_sets for k in (32, 33, 34)):
                hvcc = build_hvcc_config(
                    depacketizer.parameter_sets[32],
                    depacketizer.parameter_sets[33],
                    depacketizer.parameter_sets[34],
                )
                out_prefix = struct.pack("!I", len(hvcc)) + hvcc
                flags |= _WEBCODECS_FLAG_HAS_PARAM_SETS
                hvcc_sent = True
            return ghev_envelope(out_prefix + length_prefixed_nals(nals), ts_us, flags=flags)

        if rtp_source is not None:
            async for pkt in rtp_source:
                try:
                    au = depacketizer.feed(pkt)
                except ValueError:
                    continue
                if au is not None:
                    frame = _encode_au(au[0], au[1])
                    if frame is not None:
                        yield frame
            return

        rsd = await self._ensure_rsd(udid)
        loop = asyncio.get_running_loop()
        queue = asyncio.Queue(maxsize=128)
        sender_addr = [None]
        local_ssrc = uuid.uuid4().int & 0xFFFFFFFF

        class _RtpProto(asyncio.DatagramProtocol):
            def datagram_received(self, data, addr):
                sender_addr[0] = addr
                if queue.full():
                    try:
                        queue.get_nowait()
                    except asyncio.QueueEmpty:
                        pass
                try:
                    queue.put_nowait(data)
                except asyncio.QueueFull:
                    pass

        tunnel_entry = self._tunnels.get(udid)
        local_ip = getattr(tunnel_entry[1], "client_address", "::") if tunnel_entry else "::"
        remote_ip = getattr(tunnel_entry[1], "address", "::1") if tunnel_entry else "::1"
        transport, _ = await loop.create_datagram_endpoint(
            _RtpProto, local_addr=(local_ip, 0), family=socket.AF_INET6
        )
        receiver_port = transport.get_extra_info("sockname")[1]
        rr_task = None
        try:
            svc = await self.start_video_stream(udid)
            await svc.start_video_stream(
                receiver_ip=local_ip,
                receiver_port=receiver_port,
                sender_ip=remote_ip,
                ltrp_enabled=False,
            )

            async def _rtcp_rr_loop():
                while True:
                    await asyncio.sleep(1.0)
                    if sender_addr[0] is not None:
                        rr = build_rtcp_rr(local_ssrc, depacketizer.ssrc)
                        transport.sendto(rr, sender_addr[0])

            rr_task = asyncio.create_task(_rtcp_rr_loop())
            while True:
                pkt = await queue.get()
                try:
                    au = depacketizer.feed(pkt)
                except ValueError:
                    au = None
                if depacketizer.needs_pli and sender_addr[0] is not None and depacketizer.ssrc is not None:
                    pli = rtcp_ctrl.pli(local_ssrc, depacketizer.ssrc)
                    if pli is not None:
                        transport.sendto(pli, sender_addr[0])
                        depacketizer.needs_pli = False
                if au is not None:
                    frame = _encode_au(au[0], au[1])
                    if frame is not None:
                        yield frame
        finally:
            if rr_task is not None:
                rr_task.cancel()
            transport.close()
            try:
                await self.stop_media_stream(udid, stop_all=True)
            except Exception:
                pass

    async def close_tunnel(self, udid):
        udid = validate_udid(udid)
        async with self.lock_for(udid):
            tunnel = self.tunnels.pop(udid, None)
            if tunnel is not None:
                await asyncio.wait_for(tunnel.aclose(), timeout=5)
            await _maybe_await(self.transport_adapter.close_tunnel(udid))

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
            stream_fmt = query_map.get("format", "hvcc").lower()
            adapter = self.manager.transport_adapter
            try:
                async for frame in adapter.iter_stream_frames(udid, stream_fmt):
                    await _ws_write_frame(writer, 0x02, frame)
            except BridgeError as exc:
                await _ws_write_frame(
                    writer,
                    0x01,
                    json.dumps({"ok": False, "code": exc.code, "message": exc.message}).encode(),
                )
            await _ws_write_frame(writer, 0x08, struct.pack("!H", 1000))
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
                    if cmd.get("type") in ("launchApp", "launch_app"):
                        await self.manager.launch_app(udid, bundle)
                    else:
                        await self.manager.send_input(udid, cmd, orientation=str(msg.get("orientation", "rot0")))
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
                if "x-goat-wifi-host" in headers:
                    self.manager.set_wifi_host(udid, headers["x-goat-wifi-host"])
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
                if "x-goat-wifi-host" in headers:
                    self.manager.set_wifi_host(udid, headers["x-goat-wifi-host"])
                action = match.group(2)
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
                    await self._response(writer, 200, {"elements": await self.manager.ax_elements(udid)})
                elif method == "POST" and action == "pair-wifi":
                    wifi_host = payload.get("wifiHost", payload.get("wifi_host"))
                    await self._response(writer, 200, await self.manager.pair_wifi(udid, wifi_host=wifi_host))
                elif method == "POST" and action == "revoke-control":
                    epoch = int(payload.get("controlEpoch", 0))
                    recorded = self.manager.revoke_control(udid, epoch)
                    await self._response(writer, 200, {"ok": True, "controlEpoch": recorded})
                elif method == "POST" and action == "launch":
                    bundle = payload.get("bundleId", payload.get("bundle_id"))
                    await self.manager.launch_app(
                        udid, bundle, control_epoch=payload.get("controlEpoch")
                    )
                    await self._response(writer, 200, {"ok": True})
                elif method == "POST" and action == "input":
                    cmd = payload.get("command", payload)
                    if not isinstance(cmd, dict):
                        raise ValueError("invalid command")
                    epoch = payload.get("controlEpoch")
                    if cmd.get("type") in ("launchApp", "launch_app"):
                        await self.manager.launch_app(
                            udid, cmd.get("bundleId", cmd.get("bundle_id")), control_epoch=epoch
                        )
                    else:
                        await self.manager.send_input(
                            udid,
                            cmd,
                            orientation=str(payload.get("orientation", "rot0")),
                            control_epoch=epoch,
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
                else:
                    await self._response(writer, 404, {"code": "not_found"})
        except BridgeError as exc:
            try:
                await self._response(writer, exc.status, {"code": exc.code, "message": exc.message})
            except (ConnectionError, OSError):
                pass
        except (ValueError, UnicodeError, json.JSONDecodeError, asyncio.IncompleteReadError,
                asyncio.LimitOverrunError, asyncio.TimeoutError):
            try:
                await self._response(writer, 400, {"code": "invalid_request"})
            except (ConnectionError, OSError):
                pass
        except (ConnectionError, OSError):
            pass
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

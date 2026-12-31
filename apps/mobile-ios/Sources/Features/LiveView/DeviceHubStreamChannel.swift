import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - Device Hub WebSocket Channel & Wire Codec (`R-19D` `DeviceStreamSessionHandle`)

public enum DeviceHubSocketEvent: Sendable, Equatable {
    case opened, text(String), binary(Data), decodedFrame(width: Int, height: Int, data: Data), closed(code: UInt16, reason: String)
}

public enum DeviceHubWireEncoding: Sendable, Equatable {
    case iosServeSimBinary, androidServeEmuText, unifiedJsonText

    public static func forPath(_ wsPath: String, platform: DevicePreviewPlatform) -> DeviceHubWireEncoding {
        DeviceHubStreamCodec.isDeviceStreamRoute(wsPath) ? .unifiedJsonText : (platform == .ios ? .iosServeSimBinary : .androidServeEmuText)
    }
}

public protocol DeviceHubSocketChannel: AnyObject, Sendable {
    var events: AsyncStream<DeviceHubSocketEvent> { get }
    func sendText(_ text: String) async throws
    func sendBinary(_ data: Data) async throws
    func close(reason: String) async
}

public enum DeviceHubImageFormat: UInt8, Sendable, Equatable { case jpeg = 1, png = 2, webp = 3, h264 = 4 }

public struct DeviceHubDecodedBinaryFrame: Sendable, Equatable {
    public let seq: UInt64, width: UInt32, height: UInt32, timestampMs: UInt64
    public let format: DeviceHubImageFormat, keyframe: Bool, data: Data
}

public struct DeviceHubScreenConfig: Sendable, Equatable {
    public let width: Double, height: Double, orientation: String, inputUnavailable: Bool
    public let privacyCurtain: Bool?
    public init(width: Double, height: Double, orientation: String, inputUnavailable: Bool = false, privacyCurtain: Bool? = nil) {
        self.width = width; self.height = height; self.orientation = orientation
        self.inputUnavailable = inputUnavailable; self.privacyCurtain = privacyCurtain
    }

    /// Exact port of `packages/client-runtime/src/device/stream.ts:1525-1540` `rawPoint(x, y)`.
    public func rawPoint(_ point: DeviceNormalizedPoint, platform: DevicePreviewPlatform) -> DeviceNormalizedPoint {
        guard point.x.isFinite, point.y.isFinite else { return point }
        let cx = min(1, max(0, point.x)), cy = min(1, max(0, point.y))
        guard platform == .ios, width <= height else { return DeviceNormalizedPoint(x: cx, y: cy) }
        switch orientation {
        case "landscape_left": return DeviceNormalizedPoint(x: cy, y: 1 - cx)
        case "landscape_right": return DeviceNormalizedPoint(x: 1 - cy, y: cx)
        case "portrait_upside_down": return DeviceNormalizedPoint(x: 1 - cx, y: 1 - cy)
        default: return DeviceNormalizedPoint(x: cx, y: cy)
        }
    }
}

public enum DeviceHubWireFrame: Sendable, Equatable { case text(String), binary(Data) }

public enum DeviceHubInboundEvent: Sendable, Equatable {
    case screenConfig(DeviceHubScreenConfig), inputAdmitted, inputConnected(Bool), privacyCurtain(Bool)
    case status(DeviceStreamStatus), rawFrame(width: Int, height: Int, data: Data), unauthorized
}

/// Wire codec delegating `/ws/device-stream` route validation, `D1`/raw binary framing, and
/// canonical input JSON to Rust `pen_transport_ffi` (`R-19D`) when `GoatClientCore` is linked.
public enum DeviceHubStreamCodec {
    public static let iosMsgTouch: UInt8 = 0x03, iosMsgButton: UInt8 = 0x04, iosMsgKey: UInt8 = 0x06, iosMsgOrientation: UInt8 = 0x07
    public static let iosTagScreenConfig: UInt8 = 0x82, iosTagInputAdmitted: UInt8 = 0x83
    public static let androidMaxTextBytes = 300, androidMaxTextChunks = 64
    private static let d1HeaderBytes = 20, maxBinaryFrameBytes = 8 * 1024 * 1024

    public static func isDeviceStreamRoute(_ wsPath: String) -> Bool {
        #if canImport(GoatClientCore)
        return penIsDeviceStreamRoute(wsPath: wsPath)
        #else
        let p = String(wsPath.split(whereSeparator: { $0 == "?" || $0 == "#" }).first ?? "")
        guard !p.isEmpty, !p.contains("%"), !p.contains("//"), !p.contains("\\"),
              !p.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) || CharacterSet.whitespacesAndNewlines.contains($0) }) else { return false }
        if p == "/ws/device-stream" { return true }
        guard p.hasPrefix("/ws/device-stream/") else { return false }
        let rest = p.dropFirst("/ws/device-stream/".count)
        return !rest.isEmpty && !rest.hasSuffix("/") && rest.split(separator: "/", omittingEmptySubsequences: false).allSatisfy { !$0.isEmpty && $0 != "." && $0 != ".." }
        #endif
    }

    public static func normalizeDeviceStreamWsPath(deviceId: String?, hostId: String?, platform: DevicePreviewPlatform?) throws -> String {
        #if canImport(GoatClientCore)
        do { return try penNormalizeDeviceStreamWsPath(deviceId: deviceId, hostId: hostId, platform: platform?.rawValue) }
        catch { throw DevicePreviewError.transport(error.localizedDescription) }
        #else
        func valid(_ field: String, _ raw: String) throws -> String {
            let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !t.isEmpty, t.utf8.count <= 128, !t.contains(".."), !t.hasPrefix("."),
                  t.utf8.allSatisfy({ ($0 >= 48 && $0 <= 57) || ($0 >= 65 && $0 <= 90) || ($0 >= 97 && $0 <= 122) || $0 == 45 || $0 == 95 || $0 == 46 || $0 == 58 }) else {
                throw DevicePreviewError.transport("invalid device-stream `\(field)` parameter")
            }
            return t
        }
        var pairs: [(String, String)] = []
        if let deviceId { pairs.append(("device", try valid("device_id", deviceId))) }
        if let hostId { pairs.append(("hostId", try valid("host_id", hostId))) }
        if let platform { pairs.append(("platform", platform.rawValue)) }
        return pairs.isEmpty ? "/ws/device-stream" : "/ws/device-stream?" + pairs.map { "\(PhysicalIosDeviceEndpoints.formEncode($0.0))=\(PhysicalIosDeviceEndpoints.formEncode($0.1))" }.joined(separator: "&")
        #endif
    }

    public static func isBinaryFrame(_ data: Data) -> Bool {
        #if canImport(GoatClientCore)
        return penIsDeviceStreamBinaryFrame(data: data)
        #else
        let b = [UInt8](data)
        return (b.count >= 2 && b[0] == 0x44 && b[1] == 0x31)
            || (b.count >= 8 && b.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]))
            || (b.count >= 3 && b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF)
            || (b.count >= 12 && b[0...3] == [0x52, 0x49, 0x46, 0x46] && b[8...11] == [0x57, 0x45, 0x42, 0x50])
            || (b.count > 16 && b[0...3] == [0x53, 0x45, 0x4D, 0x55] && b[4] == 1)
            || (b.first == iosTagScreenConfig && b.count >= 3 && b[1] == 0x7B)
            || (b.first == iosTagInputAdmitted && b.count <= 256)
        #endif
    }

    public static func encodeD1Frame(seq: UInt64, width: UInt32, height: UInt32, timestampMs: UInt64, format: DeviceHubImageFormat, keyframe: Bool, data: Data) throws -> Data {
        #if canImport(GoatClientCore)
        do { return try penEncodeDeviceStreamFrame(seq: seq, width: width, height: height, timestampMs: timestampMs, format: toFfiFormat(format), keyframe: keyframe, data: data) }
        catch { throw DevicePreviewError.transport(error.localizedDescription) }
        #else
        guard !data.isEmpty, d1HeaderBytes + data.count <= maxBinaryFrameBytes,
              seq <= UInt64(UInt32.max), width <= UInt32(UInt16.max), height <= UInt32(UInt16.max) else {
            throw DevicePreviewError.transport("Invalid D1 device stream frame parameters.")
        }
        var out = Data([0x44, 0x31, format.rawValue, keyframe ? 0x01 : 0x00])
        var s = UInt32(seq).bigEndian, w = UInt16(width).bigEndian, h = UInt16(height).bigEndian, ts = timestampMs.bigEndian
        withUnsafeBytes(of: &s) { out.append(contentsOf: $0) }; withUnsafeBytes(of: &w) { out.append(contentsOf: $0) }
        withUnsafeBytes(of: &h) { out.append(contentsOf: $0) }; withUnsafeBytes(of: &ts) { out.append(contentsOf: $0) }
        out.append(data); return out
        #endif
    }

    public static func decodeBinaryFrame(_ data: Data) throws -> DeviceHubDecodedBinaryFrame {
        #if canImport(GoatClientCore)
        do {
            let f = try penDecodeDeviceStreamFrame(data: data)
            return DeviceHubDecodedBinaryFrame(seq: f.seq, width: f.width, height: f.height, timestampMs: f.timestampMs, format: fromFfiFormat(f.format), keyframe: f.keyframe, data: f.data)
        } catch {
            throw DevicePreviewError.transport(error.localizedDescription)
        }
        #else
        guard !data.isEmpty, data.count <= maxBinaryFrameBytes else { throw DevicePreviewError.transport("Device stream binary frame out of bounds.") }
        let b = [UInt8](data)
        if b.count >= 2 && b[0] == 0x44 && b[1] == 0x31 {
            guard b.count > d1HeaderBytes, let fmt = DeviceHubImageFormat(rawValue: b[2]), (b[3] & ~0x01) == 0 else {
                throw DevicePreviewError.transport("Invalid D1 device stream frame.")
            }
            let seq = UInt64((4..<8).reduce(UInt32(0)) { ($0 << 8) | UInt32(b[$1]) })
            var w = UInt32(UInt16(b[8]) << 8 | UInt16(b[9])), h = UInt32(UInt16(b[10]) << 8 | UInt16(b[11]))
            let ts = (12..<20).reduce(UInt64(0)) { ($0 << 8) | UInt64(b[$1]) }
            let body = Data(b[d1HeaderBytes...])
            if (w == 0 || h == 0), let dims = inferDimensions(body, format: fmt) {
                if w == 0 { w = UInt32(dims.width) }; if h == 0 { h = UInt32(dims.height) }
            }
            return DeviceHubDecodedBinaryFrame(seq: seq, width: w, height: h, timestampMs: ts, format: fmt, keyframe: (b[3] & 0x01) != 0, data: body)
        }
        if b.count >= 8 && b.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
            let d = PhysicalIosDeviceEndpoints.imageDimensions(data)
            return DeviceHubDecodedBinaryFrame(seq: 0, width: UInt32(d?.width ?? 0), height: UInt32(d?.height ?? 0), timestampMs: 0, format: .png, keyframe: true, data: data)
        }
        if b.count >= 3 && b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF {
            let d = PhysicalIosDeviceEndpoints.imageDimensions(data)
            return DeviceHubDecodedBinaryFrame(seq: 0, width: UInt32(d?.width ?? 0), height: UInt32(d?.height ?? 0), timestampMs: 0, format: .jpeg, keyframe: true, data: data)
        }
        if b.count >= 12 && b[0...3] == [0x52, 0x49, 0x46, 0x46] && b[8...11] == [0x57, 0x45, 0x42, 0x50] {
            let d = webpDimensions(b)
            return DeviceHubDecodedBinaryFrame(seq: 0, width: UInt32(d?.width ?? 0), height: UInt32(d?.height ?? 0), timestampMs: 0, format: .webp, keyframe: true, data: data)
        }
        if b.count > 16 && b[0...3] == [0x53, 0x45, 0x4D, 0x55] && b[4] == 1 {
            return DeviceHubDecodedBinaryFrame(seq: 0, width: 0, height: 0, timestampMs: (8..<16).reduce(0) { ($0 << 8) | UInt64(b[$1]) }, format: .h264, keyframe: (b[5] & 0x01) != 0, data: Data(b[16...]))
        }
        throw DevicePreviewError.transport("Unrecognized device stream binary image payload.")
        #endif
    }

    public static func taggedJSON(tag: UInt8, payload: [String: Any]) -> Data? {
        guard JSONSerialization.isValidJSONObject(payload),
              let json = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]) else { return nil }
        return Data([tag]) + json
    }

    private static func jsonText(_ payload: [String: Any]) -> String? {
        guard JSONSerialization.isValidJSONObject(payload),
              let json = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]) else { return nil }
        return String(decoding: json, as: UTF8.self)
    }

    public static func androidTextChunks(_ text: String) -> [String] {
        guard !text.isEmpty else { return [] }
        var chunks: [String] = [], cur = "", bytes = 0
        for scalar in text.unicodeScalars {
            let s = String(scalar), n = s.utf8.count
            if bytes > 0 && bytes + n > androidMaxTextBytes {
                chunks.append(cur); if chunks.count >= androidMaxTextChunks { return chunks }; cur = ""; bytes = 0
            }
            cur.append(s); bytes += n
        }
        if !cur.isEmpty, chunks.count < androidMaxTextChunks { chunks.append(cur) }
        return chunks
    }

    private static func safeClampedPoint(_ pt: DeviceNormalizedPoint, screen: DeviceHubScreenConfig?, platform: DevicePreviewPlatform) -> DeviceNormalizedPoint? {
        guard pt.x.isFinite, pt.y.isFinite else { return nil }
        return screen?.rawPoint(pt, platform: platform) ?? DeviceNormalizedPoint(x: min(1, max(0, pt.x)), y: min(1, max(0, pt.y)))
    }

    public static func encodeOutbound(
        _ command: DeviceInputCommand, platform: DevicePreviewPlatform, encoding: DeviceHubWireEncoding? = nil,
        screen: DeviceHubScreenConfig? = nil, nextOrientation: String? = nil
    ) -> [DeviceHubWireFrame] {
        let mode = encoding ?? (platform == .ios ? .iosServeSimBinary : .androidServeEmuText)
        let mapPt: (DeviceNormalizedPoint) -> DeviceNormalizedPoint? = { safeClampedPoint($0, screen: screen, platform: platform) }
        if mode == .unifiedJsonText { return encodeUnifiedJsonText(command, platform: platform, mapPt: mapPt, nextOrientation: nextOrientation) }
        func touch(_ phase: DeviceTouchPhase, _ pt: DeviceNormalizedPoint) -> DeviceHubWireFrame? {
            guard let mapped = mapPt(pt) else { return nil }
            switch DeviceHubWire.touchMessage(phase, mapped, platform: platform) {
            case let .iosTouch(t, x, y): return taggedJSON(tag: iosMsgTouch, payload: ["type": t, "x": x, "y": y]).map(DeviceHubWireFrame.binary)
            case let .androidTouch(a, x, y): return jsonText(["type": "touch", "action": a, "x": x, "y": y]).map(DeviceHubWireFrame.text)
            default: return nil
            }
        }
        switch command {
        case let .touch(phase, pt): return touch(phase, pt).map { [$0] } ?? []
        case let .tap(pt): return [touch(.begin, pt), touch(.end, pt)].compactMap { $0 }
        case let .swipe(from, to, ms):
            guard from.x.isFinite, from.y.isFinite, to.x.isFinite, to.y.isFinite else { return [] }
            let steps = max(2, min(12, ms / 25))
            return ([touch(.begin, from)] + (1...steps).map { i -> DeviceHubWireFrame? in
                let t = Double(i) / Double(steps)
                return touch(.move, DeviceNormalizedPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t))
            } + [touch(.end, to)]).compactMap { $0 }
        case let .button(button):
            if button == .rotate {
                return (platform == .ios ? nextOrientation.flatMap { $0.isEmpty ? nil : taggedJSON(tag: iosMsgOrientation, payload: ["orientation": $0]) } : nil).map { [.binary($0)] } ?? []
            }
            guard let name = DeviceHubWire.buttonMessage(button, platform: platform) else { return [] }
            return platform == .ios ? (taggedJSON(tag: iosMsgButton, payload: ["button": name]).map { [.binary($0)] } ?? []) : (jsonText(["type": name]).map { [.text($0)] } ?? [])
        case let .key(press, isDown):
            guard let wire = DeviceHubWire.keyMessage(press, isDown: isDown, platform: platform) else { return [] }
            switch wire {
            case let .iosKey(t, u): return taggedJSON(tag: iosMsgKey, payload: ["type": t, "usage": u]).map { [.binary($0)] } ?? []
            case .androidBack: return jsonText(["type": "back"]).map { [.text($0)] } ?? []
            case let .androidKey(k): return jsonText(["type": "key", "keycode": k]).map { [.text($0)] } ?? []
            case let .androidText(text): return androidTextChunks(text).compactMap { jsonText(["type": "text", "text": $0]).map(DeviceHubWireFrame.text) }
            case .iosTouch, .androidTouch: return []
            }
        }
    }

    public static func encodePhoneRelayInput(_ command: DeviceInputCommand) -> [String: Any]? {
        #if canImport(GoatClientCore)
        guard let ffi = toFfiInput(command, platform: .android, mapPt: { ($0.x.isFinite && $0.y.isFinite) ? $0 : nil }, nextOrientation: nil, phoneRelayOnly: true).first,
              let json = try? penEncodeDeviceStreamInputJson(input: ffi) else { return nil }
        return LiveGoatCoreClientProjections.parseJSONObject(json)
        #else
        func scale(_ v: Double) -> Int { min(10_000, max(0, Int((min(1, max(0, v)) * 10_000.0).rounded()))) }
        switch command {
        case .tap(let p), .touch(.end, let p): return (p.x.isFinite && p.y.isFinite) ? ["type": "tap", "x": scale(p.x), "y": scale(p.y)] : nil
        case let .swipe(a, b, ms): return (a.x.isFinite && a.y.isFinite && b.x.isFinite && b.y.isFinite) ? ["type": "swipe", "x1": scale(a.x), "y1": scale(a.y), "x2": scale(b.x), "y2": scale(b.y), "durationMs": min(5_000, max(1, ms))] : nil
        case .button(let btn): return (btn == .home ? "home" : btn == .appSwitcher ? "appSwitcher" : btn == .back ? "back" : nil).map { ["type": "button", "name": $0] }
        case .touch(.begin, _), .touch(.move, _): return nil
        case .key(let press, let isDown): return isDown ? domKeyName(for: press).map { ["type": "pressKey", "key": $0] } : nil
        }
        #endif
    }

    private static func encodeUnifiedJsonText(_ command: DeviceInputCommand, platform: DevicePreviewPlatform, mapPt: (DeviceNormalizedPoint) -> DeviceNormalizedPoint?, nextOrientation: String?) -> [DeviceHubWireFrame] {
        #if canImport(GoatClientCore)
        return toFfiInput(command, platform: platform, mapPt: mapPt, nextOrientation: nextOrientation, phoneRelayOnly: false)
            .compactMap { (try? penEncodeDeviceStreamInputJson(input: $0)).map(DeviceHubWireFrame.text) }
        #else
        switch command {
        case let .touch(phase, pt): guard let p = mapPt(pt) else { return [] }; return jsonText(["type": "touch", "phase": phase.rawValue, "x": p.x, "y": p.y]).map { [.text($0)] } ?? []
        case let .tap(pt): guard let p = mapPt(pt) else { return [] }; return encodePhoneRelayInput(.tap(p)).flatMap(jsonText).map { [.text($0)] } ?? []
        case let .swipe(a, b, ms): guard let p1 = mapPt(a), let p2 = mapPt(b) else { return [] }; return encodePhoneRelayInput(.swipe(from: p1, to: p2, durationMs: max(1, min(5_000, ms)))).flatMap(jsonText).map { [.text($0)] } ?? []
        case let .button(btn):
            if btn == .rotate { return (platform == .ios ? nextOrientation.flatMap { $0.isEmpty ? nil : jsonText(["type": "setOrientation", "value": $0]) } : nil).map { [.text($0)] } ?? [] }
            return (btn == .back && platform == .ios) ? [] : (encodePhoneRelayInput(.button(btn)).flatMap(jsonText).map { [.text($0)] } ?? [])
        case let .key(press, isDown):
            if platform == .android {
                guard let wire = DeviceHubWire.keyMessage(press, isDown: isDown, platform: .android) else { return [] }
                switch wire {
                case .androidBack: return jsonText(["type": "button", "name": "back"]).map { [.text($0)] } ?? []
                case .androidText(let text): return androidTextChunks(text).compactMap { jsonText(["type": "text", "text": $0]).map(DeviceHubWireFrame.text) }
                case .androidKey: return domKeyName(for: press).flatMap { jsonText(["type": "pressKey", "key": $0]) }.map { [.text($0)] } ?? []
                default: return []
                }
            }
            return domKeyName(for: press).flatMap { jsonText(["type": isDown ? "pressKey" : "keyUp", "key": $0]) }.map { [.text($0)] } ?? []
        }
        #endif
    }

    public static func decodeInboundBinary(_ data: Data, platform: DevicePreviewPlatform) -> DeviceHubInboundEvent? {
        guard !data.isEmpty else { return nil }
        if platform == .ios, let first = data.first {
            if first == iosTagInputAdmitted { return .inputAdmitted }
            if first == iosTagScreenConfig {
                return ((try? JSONSerialization.jsonObject(with: data.dropFirst())) as? [String: Any]).flatMap(parseScreenConfig).map(DeviceHubInboundEvent.screenConfig)
            }
        }
        guard let decoded = try? decodeBinaryFrame(data), decoded.format != .h264 else { return nil }
        return .rawFrame(width: Int(decoded.width), height: Int(decoded.height), data: decoded.data)
    }

    public static func decodeInboundText(_ text: String) -> DeviceHubInboundEvent? {
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(text) else { return nil }
        if let rawType = (obj["type"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !rawType.isEmpty {
            switch rawType {
            case "unauthorized": return .unauthorized
            case "input": return (strictBool(obj["connected"]) ?? strictBool(obj["inputReady"])).map(DeviceHubInboundEvent.inputConnected)
            case "curtain", "privacy_curtain":
                return (strictBool(obj["privacyCurtain"]) ?? strictBool(obj["secureScreen"]) ?? strictBool(obj["engaged"])).map(DeviceHubInboundEvent.privacyCurtain)
            case "status":
                switch (obj["status"] as? String)?.lowercased() {
                case "connecting": return .status(.connecting); case "streaming": return .status(.streaming)
                case "error": let d = (obj["detail"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines); return .status(.error((d?.isEmpty == false ? d! : nil) ?? GoatL10n.sourceText("Device stream failed.")))
                default: return nil
                }
            case "screen", "config": return parseScreenConfig(obj).map(DeviceHubInboundEvent.screenConfig)
            case "frame":
                guard let b64 = obj["data"] as? String, let img = Data(base64Encoded: b64), !img.isEmpty else { return nil }
                let d = PhysicalIosDeviceEndpoints.imageDimensions(img)
                return .rawFrame(width: max(1, strictInt(obj["width"]) ?? d?.width ?? 390), height: max(1, strictInt(obj["height"]) ?? d?.height ?? 844), data: img)
            default: return nil
            }
        }
        // Typeless control JSON (e.g. Rust `DeviceStreamSessionHandle` forwarding `0x82` serve-sim config or curtain updates).
        if let cfg = parseScreenConfig(obj) { return .screenConfig(cfg) }
        if let engaged = strictBool(obj["privacyCurtain"]) ?? strictBool(obj["secureScreen"]) { return .privacyCurtain(engaged) }
        if let ready = strictBool(obj["inputReady"]) ?? strictBool(obj["inputConnected"]) { return .inputConnected(ready) }
        if let unavail = strictBool(obj["inputUnavailable"]) { return .inputConnected(!unavail) }
        return nil
    }

    static func domKeyName(for press: DeviceKeyPress) -> String? {
        switch press.hidUsage {
        case 0x28, 0x58: "Enter"; case 0x29: "Escape"; case 0x2A: "Backspace"; case 0x2B: "Tab"; case 0x2C: "Space"
        case 0x4A: "Home"; case 0x4B: "PageUp"; case 0x4C: "Delete"; case 0x4D: "End"; case 0x4E: "PageDown"
        case 0x4F: "ArrowRight"; case 0x50: "ArrowLeft"; case 0x51: "ArrowDown"; case 0x52: "ArrowUp"
        default: (press.characters.count == 1 && (press.characters.unicodeScalars.first.map { $0.value >= 0x20 && $0.value <= 0x7E } == true)) ? press.characters : nil
        }
    }

    private static func strictBool(_ r: Any?) -> Bool? { (r as? NSNumber).flatMap { CFGetTypeID($0) == CFBooleanGetTypeID() ? $0.boolValue : nil } }
    private static func strictDouble(_ r: Any?) -> Double? { (r as? NSNumber).flatMap { CFGetTypeID($0) != CFBooleanGetTypeID() && $0.doubleValue.isFinite ? $0.doubleValue : nil } }
    private static func strictInt(_ r: Any?) -> Int? { (r as? NSNumber).flatMap { CFGetTypeID($0) != CFBooleanGetTypeID() ? $0.intValue : nil } }
    private static func parseScreenConfig(_ o: [String: Any]) -> DeviceHubScreenConfig? {
        guard let w = strictDouble(o["width"]), w > 0, let h = strictDouble(o["height"]), h > 0, let ori = o["orientation"] as? String, !ori.isEmpty else { return nil }
        let curtain = strictBool(o["privacyCurtain"]) ?? strictBool(o["secureScreen"])
        return DeviceHubScreenConfig(width: w, height: h, orientation: ori, inputUnavailable: strictBool(o["inputUnavailable"]) ?? false, privacyCurtain: curtain)
    }

    #if canImport(GoatClientCore)
    private static func toFfiFormat(_ f: DeviceHubImageFormat) -> FfiDeviceStreamImageFormat { switch f { case .jpeg: .jpeg; case .png: .png; case .webp: .webp; case .h264: .h264 } }
    private static func fromFfiFormat(_ f: FfiDeviceStreamImageFormat) -> DeviceHubImageFormat { switch f { case .jpeg: .jpeg; case .png: .png; case .webp: .webp; case .h264: .h264 } }
    static func toFfiInput(_ command: DeviceInputCommand, platform: DevicePreviewPlatform, mapPt: (DeviceNormalizedPoint) -> DeviceNormalizedPoint?, nextOrientation: String?, phoneRelayOnly: Bool) -> [FfiDeviceStreamInput] {
        switch command {
        case let .touch(phase, pt):
            guard let p = mapPt(pt) else { return [] }
            if phoneRelayOnly { return phase == .end ? [.tap(x: p.x, y: p.y)] : [] }
            return [.touch(phase: phase == .begin ? .begin : phase == .move ? .move : .end, x: p.x, y: p.y)]
        case let .tap(pt): guard let p = mapPt(pt) else { return [] }; return [.tap(x: p.x, y: p.y)]
        case let .swipe(a, b, ms): guard let p1 = mapPt(a), let p2 = mapPt(b) else { return [] }; return [.swipe(startX: p1.x, startY: p1.y, endX: p2.x, endY: p2.y, durationMs: UInt32(min(5_000, max(1, ms))))]
        case let .button(btn):
            if btn == .rotate { return (!phoneRelayOnly && platform == .ios) ? (nextOrientation.flatMap { $0.isEmpty ? nil : [.setOrientation(orientation: $0)] } ?? []) : [] }
            if !phoneRelayOnly && btn == .back && platform == .ios { return [] }
            return [.button(button: btn == .home ? .home : btn == .appSwitcher ? .appSwitcher : .back)]
        case let .key(press, isDown):
            if phoneRelayOnly { return isDown ? (domKeyName(for: press).map { [.key(key: $0, down: true)] } ?? []) : [] }
            if platform == .android {
                guard let w = DeviceHubWire.keyMessage(press, isDown: isDown, platform: .android) else { return [] }
                switch w {
                case .androidBack: return [.button(button: .back)]
                case .androidText(let text): return androidTextChunks(text).map { .text(text: $0) }
                case .androidKey: return domKeyName(for: press).map { [.key(key: $0, down: true)] } ?? []
                default: return []
                }
            }
            return domKeyName(for: press).map { [.key(key: $0, down: isDown)] } ?? []
        }
    }
    #else
    private static func inferDimensions(_ body: Data, format: DeviceHubImageFormat) -> (width: Int, height: Int)? {
        let b = [UInt8](body)
        switch format {
        case .png: return (b.count >= 8 && b.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])) ? PhysicalIosDeviceEndpoints.imageDimensions(body) : nil
        case .jpeg: return (b.count >= 2 && b[0] == 0xFF && b[1] == 0xD8) ? PhysicalIosDeviceEndpoints.imageDimensions(body) : nil
        case .webp: return webpDimensions(b)
        case .h264: return nil
        }
    }
    private static func webpDimensions(_ b: [UInt8]) -> (width: Int, height: Int)? {
        guard b.count >= 25, b[0...3] == [0x52, 0x49, 0x46, 0x46], b[8...11] == [0x57, 0x45, 0x42, 0x50] else { return nil }
        let tag = Array(b[12...15])
        if tag == [0x56, 0x50, 0x38, 0x58], b.count >= 30 { return (1 + (Int(b[24]) | Int(b[25]) << 8 | Int(b[26]) << 16), 1 + (Int(b[27]) | Int(b[28]) << 8 | Int(b[29]) << 16)) }
        if tag == [0x56, 0x50, 0x38, 0x4C], b[20] == 0x2F { let v = UInt32(b[21]) | UInt32(b[22]) << 8 | UInt32(b[23]) << 16 | UInt32(b[24]) << 24; return (Int(v & 0x3FFF) + 1, Int((v >> 14) & 0x3FFF) + 1) }
        if tag == [0x56, 0x50, 0x38, 0x20], b.count >= 30, b[23] == 0x9D, b[24] == 0x01, b[25] == 0x2A {
            let w = Int((UInt16(b[26]) | UInt16(b[27]) << 8) & 0x3FFF), h = Int((UInt16(b[28]) | UInt16(b[29]) << 8) & 0x3FFF)
            return (w > 0 && h > 0) ? (w, h) : nil
        }
        return nil
    }
    #endif
}

// MARK: - Active Hub Session

final class DeviceHubActiveSession: @unchecked Sendable {
    let id = UUID(), platform: DevicePreviewPlatform, encoding: DeviceHubWireEncoding
    private let channel: any DeviceHubSocketChannel, lock = NSLock()
    private var open = true, iosInputAdmitted = false, hostInputBlocked = false, screenConfig: DeviceHubScreenConfig?, wsFramesFlowing = false
    private var lastReportedInputConnected: Bool?, accessMode: RustLiveViewAccessMode, privacyCurtainEngaged = false

    init(platform: DevicePreviewPlatform, encoding: DeviceHubWireEncoding, channel: any DeviceHubSocketChannel, initialAccessMode: RustLiveViewAccessMode = .control) {
        self.platform = platform; self.encoding = encoding; self.channel = channel; self.accessMode = initialAccessMode
    }

    var isOpen: Bool { lock.withLock { open } }
    var hasLiveVideoFrames: Bool { lock.withLock { open && wsFramesFlowing } }
    var currentScreen: DeviceHubScreenConfig? { lock.withLock { screenConfig } }
    private var requiresIosBinaryAdmission: Bool { platform == .ios && encoding == .iosServeSimBinary }
    var isInputReady: Bool { lock.withLock { readyLocked() } }
    var hasExplicitInputRestriction: Bool { lock.withLock { screenConfig?.inputUnavailable == true || accessMode != .control || privacyCurtainEngaged || hostInputBlocked } }
    func markClosed() { lock.withLock { open = false; wsFramesFlowing = false } }
    func markWsFramesActive() { lock.withLock { wsFramesFlowing = true } }

    func setAccessMode(_ mode: RustLiveViewAccessMode) {
        lock.withLock { accessMode = mode }
        #if canImport(GoatClientCore)
        (channel as? PenDeviceHubSocketChannel)?.setAccessMode(mode)
        #endif
    }

    func setPrivacyCurtain(_ reason: RustLiveViewCurtainReason?) {
        lock.withLock { privacyCurtainEngaged = (reason != nil) }
        #if canImport(GoatClientCore)
        (channel as? PenDeviceHubSocketChannel)?.setPrivacyCurtain(reason)
        #endif
    }

    func applyPrivacyCurtain(_ engaged: Bool) -> Bool? {
        lock.withLock { privacyCurtainEngaged = engaged; return recomputeLocked() }
    }

    func applyScreenConfig(_ cfg: DeviceHubScreenConfig) -> Bool? {
        lock.withLock {
            screenConfig = cfg
            if let engaged = cfg.privacyCurtain { privacyCurtainEngaged = engaged }
            if cfg.inputUnavailable || privacyCurtainEngaged {
                guard lastReportedInputConnected != false else { return nil }; lastReportedInputConnected = false; return false
            }
            return (requiresIosBinaryAdmission && !iosInputAdmitted) ? nil : recomputeLocked()
        }
    }

    func applyIosInputAdmitted() -> Bool? { lock.withLock { iosInputAdmitted = true; return recomputeLocked() } }
    func applyExplicitInputConnected(_ connected: Bool) -> Bool? {
        lock.withLock {
            if requiresIosBinaryAdmission { iosInputAdmitted = connected } else { hostInputBlocked = !connected }
            let effective = connected && accessMode == .control && !privacyCurtainEngaged && !(screenConfig?.inputUnavailable ?? false)
            guard lastReportedInputConnected != effective else { return nil }
            lastReportedInputConnected = effective; return effective
        }
    }

    private func readyLocked() -> Bool { open && !hostInputBlocked && accessMode == .control && !privacyCurtainEngaged && !(screenConfig?.inputUnavailable ?? false) && (!requiresIosBinaryAdmission || iosInputAdmitted) }
    private func recomputeLocked() -> Bool? { let r = readyLocked(); guard lastReportedInputConnected != r else { return nil }; lastReportedInputConnected = r; return r }

    func send(_ command: DeviceInputCommand, nextOrientation: String?) async throws -> Bool {
        let (ready, screen) = lock.withLock { (readyLocked(), screenConfig) }
        guard ready else { return false }
        #if canImport(GoatClientCore)
        if encoding == .unifiedJsonText, let pen = channel as? PenDeviceHubSocketChannel {
            let mapPt: (DeviceNormalizedPoint) -> DeviceNormalizedPoint? = { pt in
                guard pt.x.isFinite, pt.y.isFinite else { return nil }
                return screen?.rawPoint(pt, platform: self.platform) ?? DeviceNormalizedPoint(x: min(1, max(0, pt.x)), y: min(1, max(0, pt.y)))
            }
            for input in DeviceHubStreamCodec.toFfiInput(command, platform: platform, mapPt: mapPt, nextOrientation: nextOrientation, phoneRelayOnly: false) { try pen.sendCanonicalInput(input) }
            return true
        }
        #endif
        let frames = DeviceHubStreamCodec.encodeOutbound(command, platform: platform, encoding: encoding, screen: screen, nextOrientation: nextOrientation)
        guard !frames.isEmpty else { return true }
        let stepMs = if case let .swipe(_, _, ms) = command, frames.count > 2 { min(20, max(1, ms / (frames.count - 1))) } else { 0 }
        for (i, frame) in frames.enumerated() {
            switch frame { case .text(let t): try await channel.sendText(t); case .binary(let d): try await channel.sendBinary(d) }
            if stepMs > 0, i + 1 < frames.count { try? await Task.sleep(for: .milliseconds(stepMs)) }
        }
        return true
    }

    func close(reason: String) async { markClosed(); await channel.close(reason: reason) }
}

#if canImport(GoatClientCore)
/// Pen 2 `/ws/device-stream` channel backed directly by Rust `DeviceStreamSessionHandle` + `DeviceStreamListener` (`R-19D`).
final class PenDeviceHubSocketChannel: DeviceHubSocketChannel, DeviceStreamListener, @unchecked Sendable {
    private let socketID: String, lock = NSLock()
    private var transport: PenTransportManager?, session: DeviceStreamSessionHandle?
    private var isOpen = false, closed = false, openFailure: (any Error)?, openContinuation: CheckedContinuation<Void, any Error>?
    private let streamPair: (stream: AsyncStream<DeviceHubSocketEvent>, continuation: AsyncStream<DeviceHubSocketEvent>.Continuation)
    var events: AsyncStream<DeviceHubSocketEvent> { streamPair.stream }

    init(transport: PenTransportManager, session: DeviceStreamSessionHandle, socketID: String) {
        self.transport = transport; self.session = session; self.socketID = socketID
        var cont: AsyncStream<DeviceHubSocketEvent>.Continuation!
        self.streamPair = (AsyncStream(bufferingPolicy: .bufferingNewest(64)) { cont = $0 }, cont)
    }

    func open(options: PenOpenOptions) async throws {
        guard let h = lock.withLock({ closed ? nil : session }) else { throw DevicePreviewError.transport("Device hub stream is closed.") }
        try h.open(options: options, listener: self)
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Void, any Error>) in
                let imm: Result<Void, any Error>? = lock.withLock {
                    if isOpen { return .success(()) }
                    if closed { return .failure(openFailure ?? DevicePreviewError.transport("Device hub stream closed before opening.")) }
                    openContinuation = cont; return nil
                }
                if let imm { cont.resume(with: imm) }
            }
        } onCancel: { Task { await self.close(reason: "open_cancelled") } }
    }

    func setAccessMode(_ mode: RustLiveViewAccessMode) {
        if let h = lock.withLock({ closed ? nil : session }) { try? h.setAccessMode(mode: mode == .off ? .off : mode == .viewOnly ? .viewOnly : .control) }
    }
    func setPrivacyCurtain(_ reason: RustLiveViewCurtainReason?) {
        let state: FfiPrivacyCurtainState = reason.map { r in
            let ffi: FfiPrivacyCurtainReason = switch r {
            case .awaitingVerification: .awaitingVerification; case .secureField: .secureField; case .screenLocked: .screenLocked
            case .privateWindow: .privateWindow; case .appNotApproved: .appNotApproved; case .permissionMissing: .permissionMissing
            case .accessOff: .accessOff; case .authWall: .authWall; case .captcha: .captcha; case .unknown: .unknown
            }
            return .engaged(reason: ffi)
        } ?? .clear
        if let h = lock.withLock({ closed ? nil : session }) { try? h.setPrivacyCurtain(curtain: state) }
    }
    func sendCanonicalInput(_ input: FfiDeviceStreamInput) throws {
        guard let h = lock.withLock({ closed ? nil : session }) else { throw DevicePreviewError.transport("Device hub stream is closed.") }
        try h.sendInput(input: input)
    }

    func onOpen(path: PenPathKind) throws {
        lock.withLock { () -> CheckedContinuation<Void, any Error>? in guard !closed else { return nil }; isOpen = true; defer { openContinuation = nil }; return openContinuation }?.resume(returning: ())
        streamPair.continuation.yield(.opened)
    }
    func onImageFrame(frame: FfiDeviceStreamBinaryFrame) throws {
        guard frame.format != .h264 else { return }
        streamPair.continuation.yield(.decodedFrame(width: Int(frame.width), height: Int(frame.height), data: frame.data))
    }
    func onControlEvent(eventJson: String) throws { streamPair.continuation.yield(.text(eventJson)) }
    func onInputReady(ready: Bool) throws { streamPair.continuation.yield(.text(#"{"type":"input","connected":\#(ready)}"#)) }
    func onClose(event: PenCloseEvent) throws {
        let err: DevicePreviewError = (event.code == 1008 || event.code == 4401) ? .unauthorized : .transport(event.reason.isEmpty ? "Device hub stream closed (\(event.code))." : event.reason)
        let (ok, cont, mgr, _) = detach(error: err); cont?.resume(throwing: err)
        if ok { streamPair.continuation.yield(.closed(code: event.code, reason: event.reason)); streamPair.continuation.finish() }
        if let mgr { DispatchQueue.global(qos: .utility).async { mgr.shutdown() } }
    }
    func sendText(_ text: String) async throws {
        guard let mgr = lock.withLock({ closed ? nil : transport }) else { throw DevicePreviewError.transport("Device hub stream is closed.") }
        try mgr.sendText(socketId: socketID, text: text)
    }
    func sendBinary(_ data: Data) async throws {
        guard let mgr = lock.withLock({ closed ? nil : transport }) else { throw DevicePreviewError.transport("Device hub stream is closed.") }
        try mgr.sendDeviceStreamBinary(socketId: socketID, data: data)
    }
    func close(reason: String) async {
        let (ok, cont, mgr, h) = detach(error: DevicePreviewError.transport("Device hub stream closed (\(reason))."))
        cont?.resume(throwing: DevicePreviewError.transport("Device hub stream closed (\(reason))."))
        guard ok else { return }
        _ = try? h?.close(reason: reason)
        if let mgr { _ = try? mgr.closeSocket(socketId: socketID, code: 1000, reason: reason); DispatchQueue.global(qos: .utility).async { mgr.shutdown() } }
        streamPair.continuation.finish()
    }
    private func detach(error: any Error) -> (Bool, CheckedContinuation<Void, any Error>?, PenTransportManager?, DeviceStreamSessionHandle?) {
        lock.withLock {
            guard !closed else { return (false, nil, nil, nil) }
            closed = true; openFailure = error
            defer { openContinuation = nil; transport = nil; session = nil }
            return (true, openContinuation, transport, session)
        }
    }
}
#endif

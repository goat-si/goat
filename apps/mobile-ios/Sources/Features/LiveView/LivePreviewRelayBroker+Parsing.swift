import Foundation

extension LivePreviewRelayBroker {
    static func parseLiveAccessMode(_ raw: Any?) -> DeviceLiveAccessMode? {
        (raw as? String).flatMap { DeviceLiveAccessMode(rawValue: $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) }
    }

    static func curtainReason(for wire: String) -> RustLiveViewCurtainReason {
        switch wire.lowercased() {
        case "secure_field": return .secureField
        case "screen_locked": return .screenLocked
        case "private_window": return .privateWindow
        case "app_not_approved": return .appNotApproved
        case "permission_missing": return .permissionMissing
        case "live_access_off": return .accessOff
        case "auth_wall": return .authWall
        case "captcha": return .captcha
        default: return .unknown
        }
    }

    static func parseControlState(_ obj: [String: Any]) -> RemoteBrowserControlState? {
        guard let controllerStr = obj["controller"] as? String else { return nil }
        return RemoteBrowserControlState(
            tabId: (obj["tabId"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            controller: RemoteBrowserController(wire: controllerStr),
            canOperate: (obj["canOperate"] as? Bool) ?? false,
            generation: LiveGoatCoreClientProjections.uint64Value(obj["generation"]).map(Int.init) ?? 0,
            viewportWidth: LiveGoatCoreClientProjections.uint64Value(obj["viewportWidth"]).map(Int.init),
            viewportHeight: LiveGoatCoreClientProjections.uint64Value(obj["viewportHeight"]).map(Int.init)
        )
    }

    static func parsePreviewFrameEvent(_ eventObj: [String: Any], tabID: String?) -> RemoteBrowserFrameEvent? {
        guard let eventType = (eventObj["type"] as? String)?.lowercased() else { return nil }
        if eventType == "unavailable" {
            return .unavailable(reason: (eventObj["reason"] as? String) ?? "load_failed")
        }
        guard eventType == "frame",
              let seq = LiveGoatCoreClientProjections.uint64Value(eventObj["seq"]).map(Int.init),
              let width = LiveGoatCoreClientProjections.uint64Value(eventObj["width"]).map(Int.init),
              let height = LiveGoatCoreClientProjections.uint64Value(eventObj["height"]).map(Int.init),
              let dataB64 = eventObj["data"] as? String,
              let data = Data(base64Encoded: dataB64) else { return nil }
        let extractPoint: ([String: Any]?) -> RemoteBrowserNormalizedPoint? = { obj in
            guard let obj else { return nil }
            if let fx = (obj["fx"] as? NSNumber)?.doubleValue, let fy = (obj["fy"] as? NSNumber)?.doubleValue, fx.isFinite, fy.isFinite {
                return RemoteBrowserNormalizedPoint(x: min(1, max(0, fx)), y: min(1, max(0, fy)))
            }
            if let x = (obj["x"] as? NSNumber)?.doubleValue, let y = (obj["y"] as? NSNumber)?.doubleValue, x.isFinite, y.isFinite {
                return RemoteBrowserNormalizedPoint(x: min(1, max(0, x)), y: min(1, max(0, y)))
            }
            return nil
        }
        let cursorState = eventObj["cursorState"] as? [String: Any]
        let cursor = eventObj["cursor"] as? [String: Any]
        let cursorPhase = (cursorState?["phase"] as? String) ?? (cursor?["phase"] as? String)
        let phaseHidden = cursorPhase.map { $0.lowercased() == "hidden" || $0.lowercased() == "yielded" } ?? false
        let cursorPoint: RemoteBrowserNormalizedPoint? = phaseHidden ? nil : (
            extractPoint(cursorState?["point"] as? [String: Any])
                ?? extractPoint(cursorState?["position"] as? [String: Any])
                ?? extractPoint(cursorState)
                ?? extractPoint(cursor?["point"] as? [String: Any])
                ?? extractPoint(cursor?["position"] as? [String: Any])
                ?? extractPoint(cursor)
        )
        return .frame(RemoteBrowserFrame(
            tabId: (eventObj["tabId"] as? String) ?? tabID,
            seq: seq, width: width, height: height,
            viewportWidth: LiveGoatCoreClientProjections.uint64Value(eventObj["viewportWidth"]).map(Int.init),
            viewportHeight: LiveGoatCoreClientProjections.uint64Value(eventObj["viewportHeight"]).map(Int.init),
            mime: (eventObj["mime"] as? String) ?? "image/jpeg",
            data: data,
            capturedAtMs: LiveGoatCoreClientProjections.uint64Value(eventObj["capturedAt"]).map(Int64.init),
            cursor: cursorPoint,
            cursorPhase: cursorPhase
        ))
    }
}

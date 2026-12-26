import CoreGraphics
import Foundation

// Live hub input (pass-3 P3C-11): RN's hub page forwards one pointer's begin, move and end as they happen and the
// keys typed while the picture has focus (apps/mobile/src/features/devices/device-stream.browser.ts:159-190;
// packages/client-runtime/src/device/stream.ts:1580-1600). A physical iPhone keeps taps only.

/// RN sendTouch phase. A cancelled or lost pointer ends with "end", as RN does for pointercancel.
public enum DeviceTouchPhase: String, Sendable, Equatable, Hashable, CaseIterable {
    case begin, move, end
}

/// One hardware key as UIKit reports it: the HID usage (UIKey.keyCode is a UIKeyboardHIDUsage), the characters it
/// types and the two modifiers RN checks.
public struct DeviceKeyPress: Sendable, Equatable, Hashable {
    public let hidUsage: Int
    public let characters: String
    public let command: Bool
    public let control: Bool

    public init(hidUsage: Int, characters: String, command: Bool, control: Bool) {
        self.hidUsage = hidUsage
        self.characters = characters
        self.command = command
        self.control = control
    }
}

/// What the hub socket receives for one input (stream.ts sendTouch, sendKey). iOS touch points are still
/// frame-normalized here; the transport remaps them for a rotated framebuffer (stream.ts rawPoint, 1531-1544).
public enum DeviceHubWireMessage: Sendable, Equatable, Hashable {
    case iosTouch(type: String, x: Double, y: Double)
    case androidTouch(action: String, x: Double, y: Double)
    case iosKey(type: String, usage: Int)
    case androidBack
    case androidKey(keycode: Int)
    case androidText(String)
}

public extension DeviceHubWire {
    static func touchMessage(_ phase: DeviceTouchPhase, _ point: DeviceNormalizedPoint, platform: DevicePreviewPlatform) -> DeviceHubWireMessage {
        switch platform {
        case .ios:
            return .iosTouch(type: phase.rawValue, x: point.x, y: point.y)
        case .android:
            let action = switch phase {
            case .begin: "down"
            case .move: "move"
            case .end: "up"
            }
            return .androidTouch(action: action, x: point.x, y: point.y)
        }
    }

    /// stream.ts sendKey: iOS sends the HID usage of keys in RN's table, down and up. Android ignores key-up, maps
    /// Escape to back, a few keys to keycodes, and sends one plain character as text.
    static func keyMessage(_ press: DeviceKeyPress, isDown: Bool, platform: DevicePreviewPlatform) -> DeviceHubWireMessage? {
        switch platform {
        case .ios:
            guard iosKeyUsages.contains(press.hidUsage) else { return nil }
            return .iosKey(type: isDown ? "down" : "up", usage: press.hidUsage)
        case .android:
            guard isDown else { return nil }
            if press.hidUsage == 0x29 { return .androidBack }
            if let keycode = androidKeycodes[press.hidUsage] { return .androidKey(keycode: keycode) }
            guard press.characters.utf16.count == 1, !press.command, !press.control else { return nil }
            return .androidText(press.characters)
        }
    }

    /// hidUsageForCode and HID_USAGE_BY_CODE (stream.ts:329-382): letters, digits, the editing and punctuation
    /// keys, arrows, the keypad and the eight modifiers.
    static let iosKeyUsages: Set<Int> = {
        var usages = Set(0x04...0x27)
        usages.formUnion(0x28...0x31)
        usages.formUnion(0x33...0x38)
        usages.insert(0x4C)
        usages.formUnion(0x4F...0x52)
        usages.formUnion(0x54...0x63)
        usages.insert(0x67)
        usages.formUnion(0xE0...0xE7)
        return usages
    }()

    /// ANDROID_KEYCODE_BY_KEY (stream.ts:385-398) by the HID usage of the key RN names. Enter covers the keypad
    /// Enter too, whose KeyboardEvent.key is also "Enter".
    static let androidKeycodes: [Int: Int] = [
        0x52: 19, 0x51: 20, 0x50: 21, 0x4F: 22, 0x2B: 61, 0x28: 66, 0x58: 66, 0x2A: 67, 0x4C: 112,
        0x4A: 122, 0x4D: 123, 0x4B: 92, 0x4E: 93,
    ]
}

public extension DevicePreviewGeometry {
    /// device-stream.browser.ts:159-165: a pointer position as 0...1 of the drawn frame, clamped, not rounded.
    static func framePoint(_ location: CGPoint, container: CGSize, media: CGSize?) -> DeviceNormalizedPoint? {
        guard location.x.isFinite, location.y.isFinite,
              let rect = containRect(container: container, media: media), rect.width > 0, rect.height > 0
        else { return nil }
        let x = Double((location.x - rect.minX) / rect.width)
        let y = Double((location.y - rect.minY) / rect.height)
        return DeviceNormalizedPoint(x: min(1, max(0, x)), y: min(1, max(0, y)))
    }
}

/// Viewer status copy that differs between the hub viewer and a physical iPhone.
public enum DevicePreviewStatusCopy {
    /// PhysicalIosDevicePreview.tsx:537 uses three dots; DeviceStreamWebView.tsx:238 an ellipsis.
    public static func connecting(isPhysical: Bool) -> String {
        GoatL10n.sourceText(isPhysical ? "Connecting to device..." : "Connecting to device…")
    }

    /// PhysicalIosDevicePreview.tsx:525 Retry; DeviceStreamWebView.tsx:234 Reconnect.
    public static func retryTitle(isPhysical: Bool) -> String {
        GoatL10n.sourceText(isPhysical ? "Retry" : "Reconnect")
    }
}

/// Converts a sequence of live pointer touch phases (`.begin` -> `.move` -> `.end`) into an
/// atomic tap or swipe command so simulators/emulators over request-based transports never lose
/// drag/swipe gestures (`P0-18`).
public struct DeviceTouchGestureSynthesizer: Sendable {
    public static let swipeThresholdNormalized: Double = 0.04
    public static let minSwipeDurationMs: Int = 80
    public static let maxSwipeDurationMs: Int = 2_000

    private struct ActiveTouch: Sendable {
        let startPoint: DeviceNormalizedPoint
        let startTimeMs: UInt64
        var lastPoint: DeviceNormalizedPoint
        var maxDistance: Double
    }

    private var activeByKey: [String: ActiveTouch] = [:]

    public init() {}

    public mutating func ingest(
        key: String,
        phase: DeviceTouchPhase,
        point: DeviceNormalizedPoint,
        nowMs: UInt64
    ) -> DeviceInputCommand? {
        switch phase {
        case .begin:
            activeByKey[key] = ActiveTouch(
                startPoint: point,
                startTimeMs: nowMs,
                lastPoint: point,
                maxDistance: 0
            )
            return nil
        case .move:
            guard var active = activeByKey[key] else {
                activeByKey[key] = ActiveTouch(
                    startPoint: point,
                    startTimeMs: nowMs,
                    lastPoint: point,
                    maxDistance: 0
                )
                return nil
            }
            let dist = hypot(point.x - active.startPoint.x, point.y - active.startPoint.y)
            active.lastPoint = point
            active.maxDistance = max(active.maxDistance, dist)
            activeByKey[key] = active
            return nil
        case .end:
            guard let active = activeByKey.removeValue(forKey: key) else {
                return .tap(point)
            }
            let endDist = hypot(point.x - active.startPoint.x, point.y - active.startPoint.y)
            let totalDist = max(active.maxDistance, endDist)
            if totalDist >= Self.swipeThresholdNormalized {
                let elapsed = nowMs >= active.startTimeMs ? Int(clamping: nowMs - active.startTimeMs) : Self.minSwipeDurationMs
                let durationMs = min(Self.maxSwipeDurationMs, max(Self.minSwipeDurationMs, elapsed))
                return .swipe(from: active.startPoint, to: point, durationMs: durationMs)
            }
            return .tap(point)
        }
    }

    public mutating func clear(key: String) {
        activeByKey.removeValue(forKey: key)
    }

    public mutating func clearPrefix(_ prefix: String) {
        for key in Array(activeByKey.keys) where key.hasPrefix(prefix) {
            activeByKey.removeValue(forKey: key)
        }
    }
}

import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public enum RustThemePreference: String, Sendable, Equatable { case system, light, dark }
public enum RustAgentVisibilityScope: String, Sendable, Equatable { case ownedAgentsOnly = "owned_agents_only", allWorkspaceAgents = "all_workspace_agents" }
public enum RustNotificationPrivacyMode: String, Sendable, Equatable { case safeGeneric = "safe_generic", fullPreview = "full_preview" }

public struct RustClientPreferences: Sendable, Equatable {
    public var theme: RustThemePreference
    public var agentVisibility: RustAgentVisibilityScope
    public var notificationPrivacy: RustNotificationPrivacyMode
    public var compactDensity, hapticsEnabled, liveActivitiesEnabled, syncHostTheme: Bool
    public var activeMachineID: String?
    public var locale: String

    public static let defaults = RustClientPreferences(
        theme: .system, agentVisibility: .ownedAgentsOnly, notificationPrivacy: .safeGeneric,
        compactDensity: false, hapticsEnabled: true, liveActivitiesEnabled: true,
        syncHostTheme: true, activeMachineID: nil, locale: "system"
    )
}

#if canImport(GoatClientCore)
extension RustClientPreferences {
    init(_ ffi: GoatClientCore.FfiClientPreferences) {
        theme = switch ffi.theme { case .system: .system; case .light: .light; case .dark: .dark }
        agentVisibility = switch ffi.agentVisibility { case .ownedAgentsOnly: .ownedAgentsOnly; case .allWorkspaceAgents: .allWorkspaceAgents }
        notificationPrivacy = switch ffi.notificationPrivacy { case .safeGeneric: .safeGeneric; case .fullPreview: .fullPreview }
        compactDensity = ffi.compactDensity; hapticsEnabled = ffi.hapticsEnabled; liveActivitiesEnabled = ffi.liveActivitiesEnabled
        syncHostTheme = ffi.syncHostTheme; activeMachineID = ffi.activeMachineId; locale = ffi.locale
    }
}
#endif

/// Thin adapter over Rust `PreferencesStoreHandle` (`crates/goat2-client-ffi/src/core_platform_ffi/handles.rs`).
public final class RustPreferencesStore: @unchecked Sendable {
    public static let shared = RustPreferencesStore()
    #if canImport(GoatClientCore)
    private let handle: GoatClientCore.PreferencesStoreHandle
    #else
    private let lock = NSLock()
    private var current = RustClientPreferences.defaults
    private var rev: UInt64 = 0
    #endif

    public init() {
        #if canImport(GoatClientCore)
        self.handle = GoatClientCore.PreferencesStoreHandle()
        #endif
    }

    public init(fromJSON rawJSON: String) throws {
        #if canImport(GoatClientCore)
        self.handle = try GoatClientCore.PreferencesStoreHandle.fromJson(rawJson: rawJSON)
        #else
        _ = try applyPatchJSON(rawJSON)
        #endif
    }

    public func snapshot() throws -> RustClientPreferences {
        #if canImport(GoatClientCore)
        RustClientPreferences(try handle.snapshot())
        #else
        lock.withLock { current }
        #endif
    }

    public func revision() throws -> UInt64 {
        #if canImport(GoatClientCore)
        try handle.revision()
        #else
        lock.withLock { rev }
        #endif
    }

    @discardableResult
    public func applyPatchJSON(_ patchJSON: String) throws -> RustClientPreferences {
        #if canImport(GoatClientCore)
        return RustClientPreferences(try handle.applyPatchJson(patchJson: patchJSON))
        #else
        guard let obj = try? JSONSerialization.jsonObject(with: Data(patchJSON.utf8)) as? [String: Any] else {
            throw RustSettingsSuiteError.invalidJSON(reason: "preferences patch must be a JSON object")
        }
        return try lock.withLock {
            var next = current, seen: Set<String> = []
            func mark(_ key: String) throws {
                guard seen.insert(key).inserted else { throw RustSettingsSuiteError.invalidInput(field: key, reason: "conflicting key") }
            }
            for (k, v) in obj {
                switch k {
                case "theme":
                    try mark("theme")
                    guard let s = v as? String, let t = RustThemePreference(rawValue: s) else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "invalid") }
                    next.theme = t
                case "agentVisibility", "agent_visibility":
                    try mark("agentVisibility")
                    guard let s = v as? String, let a = RustAgentVisibilityScope(rawValue: s) else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "invalid") }
                    next.agentVisibility = a
                case "notificationPrivacy", "notification_privacy":
                    try mark("notificationPrivacy")
                    guard let s = v as? String, let p = RustNotificationPrivacyMode(rawValue: s) else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "invalid") }
                    next.notificationPrivacy = p
                case "compactDensity", "compact_density":
                    try mark("compactDensity"); guard let b = v as? Bool else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "bool") }; next.compactDensity = b
                case "hapticsEnabled", "haptics_enabled":
                    try mark("hapticsEnabled"); guard let b = v as? Bool else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "bool") }; next.hapticsEnabled = b
                case "activeMachineId", "active_machine_id":
                    try mark("activeMachineId")
                    if v is NSNull { next.activeMachineID = nil }
                    else if let s = (v as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                            !s.isEmpty, s.utf8.count <= 128, !s.utf8.contains(where: { $0 <= 0x20 || $0 == 0x7F }) { next.activeMachineID = s }
                    else { throw RustSettingsSuiteError.invalidInput(field: "activeMachineId", reason: "invalid") }
                case "liveActivitiesEnabled", "live_activities_enabled":
                    try mark("liveActivitiesEnabled"); guard let b = v as? Bool else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "bool") }; next.liveActivitiesEnabled = b
                case "syncHostTheme", "sync_host_theme":
                    try mark("syncHostTheme"); guard let b = v as? Bool else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "bool") }; next.syncHostTheme = b
                case "locale":
                    try mark("locale")
                    guard let s = (v as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty, s.utf8.count <= 32,
                          s.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }) else { throw RustSettingsSuiteError.invalidInput(field: k, reason: "invalid") }
                    next.locale = s
                default: throw RustSettingsSuiteError.invalidInput(field: "unknown", reason: "unknown key")
                }
            }
            if next != current { current = next; rev &+= 1 }
            return current
        }
        #endif
    }

    public func toJSON() throws -> String {
        #if canImport(GoatClientCore)
        return try handle.toJson()
        #else
        let s = try snapshot()
        let obj: [String: Any] = [
            "theme": s.theme.rawValue, "agentVisibility": s.agentVisibility.rawValue, "notificationPrivacy": s.notificationPrivacy.rawValue,
            "compactDensity": s.compactDensity, "hapticsEnabled": s.hapticsEnabled, "activeMachineId": s.activeMachineID as Any? ?? NSNull(),
            "liveActivitiesEnabled": s.liveActivitiesEnabled, "syncHostTheme": s.syncHostTheme, "locale": s.locale,
        ]
        return String(decoding: try JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]), as: UTF8.self)
        #endif
    }

    @discardableResult
    public func resetDefaults() throws -> RustClientPreferences {
        #if canImport(GoatClientCore)
        RustClientPreferences(try handle.resetDefaults())
        #else
        lock.withLock { if current != .defaults { current = .defaults; rev &+= 1 }; return current }
        #endif
    }

    public func applyPatch(_ fields: [String: Any]) {
        guard JSONSerialization.isValidJSONObject(fields),
              let data = try? JSONSerialization.data(withJSONObject: fields),
              let json = String(data: data, encoding: .utf8) else { return }
        _ = try? applyPatchJSON(json)
    }
}

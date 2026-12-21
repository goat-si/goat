import Foundation

/// Value types of the device preference document (RN state/mobile-preferences.ts and the libs it cites).

/// Return key behaviour in the composer (RN lib/composerEnterBehavior.ts).
public enum ComposerEnterBehavior: String, CaseIterable, Sendable, Equatable, Codable {
    case send
    case newline
}

/// What a message sent while the agent runs does (RN lib/followUpBehavior.ts).
public enum FollowUpBehavior: String, CaseIterable, Sendable, Equatable {
    case queue
    case steer
}

/// Sidebar project grouping (RN SidebarProjectGroupingMode).
public enum ProjectGroupingMode: String, CaseIterable, Sendable, Equatable {
    case repository
    case repositoryPath = "repository_path"
    case separate
}

/// Color scheme (RN MobileThemeMode).
public enum SettingsThemeMode: String, CaseIterable, Sendable, Equatable, Hashable {
    case system
    case light
    case dark
}

/// One appearance a theme card can set (RN MobileThemeAppearance).
public enum SettingsThemeAppearance: String, CaseIterable, Sendable, Equatable {
    case light
    case dark
}

/// How much tool work a thread shows (RN ToolCallVisibility).
public enum SettingsToolCallVisibility: String, CaseIterable, Sendable, Equatable {
    case showAll
    case hideSuccessful
    case hideAll
    case zen
}

/// Microphone kind (RN MicrophoneKind). Raw values match the preference document.
public enum SettingsMicrophoneKind: String, CaseIterable, Sendable, Equatable {
    case wired
    case bluetooth
    case builtIn
    case carPlay

    public static let deviceKinds: Set<SettingsMicrophoneKind> = [.wired, .bluetooth]

    public var rank: Int { Self.allCases.firstIndex(of: self) ?? 0 }
}

/// One saved microphone row (RN MicrophoneEntry). A device has uid and name; a kind row does not.
public struct SettingsMicrophoneEntry: Equatable, Sendable {
    public var kind: SettingsMicrophoneKind
    public var uid: String?
    public var name: String?

    public init(kind: SettingsMicrophoneKind, uid: String? = nil, name: String? = nil) {
        self.kind = kind
        self.uid = uid
        self.name = name
    }

    public var isDevice: Bool {
        uid != nil && name != nil && SettingsMicrophoneKind.deviceKinds.contains(kind)
    }

    public var storageKey: String {
        if isDevice, let uid { return uid }
        return "kind:" + kind.rawValue
    }

    func jsonObject() -> [String: Any] {
        var object: [String: Any] = ["kind": kind.rawValue]
        if let uid, let name, SettingsMicrophoneKind.deviceKinds.contains(kind) {
            object["uid"] = uid
            object["name"] = name
        }
        return object
    }
}

enum SettingsThemeID {
    static let materialYou = "material-you"

    static func canonical(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !trimmed.isEmpty else {
            return nil
        }
        if trimmed == materialYou { return materialYou }
        switch trimmed {
        case "goat-code", "stock", "default", "goat":
            return GoatThemePaletteID.stock.rawValue
        case "goat-chat":
            return GoatThemePaletteID.goatChat.rawValue
        case "grove":
            return GoatThemePaletteID.grove.rawValue
        case "ocean":
            return GoatThemePaletteID.ocean.rawValue
        case "ember":
            return GoatThemePaletteID.ember.rawValue
        case "iris":
            return GoatThemePaletteID.iris.rawValue
        default:
            return nil
        }
    }

    static func palette(_ raw: String?) -> GoatThemePaletteID? {
        guard let canonical = canonical(raw), canonical != materialYou else { return nil }
        return GoatThemePaletteID(rawValue: canonical)
    }
}

enum SettingsAppearanceMath {
    static let defaultBase = 16
    static let minBase = 11
    static let maxBase = 22
    static let defaultTerminal = 10.5
    static let minTerminal = 6.0
    static let maxTerminal = 14.0
    static let terminalStep = 0.5
    static let defaultCode = 12
    static let minCode = 8
    static let maxCode = 18

    static func clampBase(_ value: Double) -> Int {
        Int(min(Double(maxBase), max(Double(minBase), value.rounded())))
    }

    static func clampTerminal(_ value: Double) -> Double {
        min(maxTerminal, max(minTerminal, value))
    }

    static func snapTerminal(_ value: Double) -> Double {
        clampTerminal((value / terminalStep).rounded() * terminalStep)
    }

    static func clampCode(_ value: Double) -> Int {
        Int(min(Double(maxCode), max(Double(minCode), value.rounded())))
    }

    static func deriveTerminal(base: Int) -> Double {
        let scale = Double(clampBase(Double(base))) / Double(defaultBase)
        return clampTerminal((defaultTerminal * scale * 2).rounded() / 2)
    }

    static func deriveCode(base: Int) -> Int {
        let scale = Double(clampBase(Double(base))) / Double(defaultBase)
        return clampCode(Double(defaultCode) * scale)
    }

    static func pointsLabel(_ value: Double, fractionDigits: Int) -> String {
        let formatter = NumberFormatter()
        formatter.minimumFractionDigits = fractionDigits
        formatter.maximumFractionDigits = fractionDigits
        let number = formatter.string(from: NSNumber(value: value)) ?? ""
        return number + " pt"
    }
}

enum SettingsMicrophoneOrder {
    static func normalize(_ entry: SettingsMicrophoneEntry) -> SettingsMicrophoneEntry {
        if let uid = entry.uid, let name = entry.name, SettingsMicrophoneKind.deviceKinds.contains(entry.kind) {
            return SettingsMicrophoneEntry(kind: entry.kind, uid: uid, name: name)
        }
        return SettingsMicrophoneEntry(kind: entry.kind)
    }

    static func resolved(_ saved: [SettingsMicrophoneEntry]) -> [SettingsMicrophoneEntry] {
        var order: [SettingsMicrophoneEntry] = []
        var keys = Set<String>()
        for entry in saved {
            let row = normalize(entry)
            if keys.contains(row.storageKey) { continue }
            keys.insert(row.storageKey)
            order.append(row)
        }
        for kind in SettingsMicrophoneKind.allCases {
            let kindKey = "kind:" + kind.rawValue
            if keys.contains(kindKey) { continue }
            let lastDevice = order.lastIndex { $0.kind == kind }
            let below = order.firstIndex { !$0.isDevice && $0.kind.rank > kind.rank }
            let index: Int
            if let lastDevice {
                index = lastDevice + 1
            } else if let below {
                index = below
            } else {
                index = order.count
            }
            order.insert(SettingsMicrophoneEntry(kind: kind), at: index)
            keys.insert(kindKey)
        }
        return order
    }
}

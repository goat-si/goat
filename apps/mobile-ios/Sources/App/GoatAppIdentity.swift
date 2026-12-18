import Foundation

/// Pen relay routing channel (Architecture Section 1.1).
///
/// Explicitly avoids the legacy RN prefix trap (`bundleID.hasPrefix("si.goat.goat2.mobile.dev")`)
/// by resolving from `GOATPenChannel` Info.plist build config or `.dev` bundle suffix.
public enum GoatPenChannel: String, Sendable, Equatable, Codable {
    case release
    case dev
}

/// Parameterized app identity resolved from Info.plist / xcconfig so `GOAT2Native` (preview),
/// `GOAT2NativeDev` (dev), and M5 production cutover (`si.goat.goat2.mobile`) share one codebase.
public struct GoatAppIdentity: Sendable, Equatable {
    public static let appleTeamID = "U9ATA49N28"

    public let bundleIdentifier: String
    public let displayName: String
    public let urlScheme: String
    public let keychainAccessGroup: String
    public let appGroupIdentifier: String
    public let penChannel: GoatPenChannel

    public init(
        bundleIdentifier: String,
        displayName: String,
        urlScheme: String,
        keychainAccessGroup: String,
        appGroupIdentifier: String,
        penChannel: GoatPenChannel
    ) {
        self.bundleIdentifier = bundleIdentifier
        self.displayName = displayName
        self.urlScheme = urlScheme
        self.keychainAccessGroup = keychainAccessGroup
        self.appGroupIdentifier = appGroupIdentifier
        self.penChannel = penChannel
    }

    public static let preview = GoatAppIdentity(
        bundleIdentifier: "si.goat.goat2.native",
        displayName: "GOAT 2 Native",
        urlScheme: "goat2-native",
        keychainAccessGroup: "\(appleTeamID).si.goat.goat2.native",
        appGroupIdentifier: "group.si.goat.goat2.native",
        penChannel: .release
    )

    public static let dev = GoatAppIdentity(
        bundleIdentifier: "si.goat.goat2.native.dev",
        displayName: "GOAT 2 Native Dev",
        urlScheme: "goat2-native-dev",
        keychainAccessGroup: "\(appleTeamID).si.goat.goat2.native.dev",
        appGroupIdentifier: "group.si.goat.goat2.native.dev",
        penChannel: .dev
    )

    public static let productionCutover = GoatAppIdentity(
        bundleIdentifier: "si.goat.goat2.mobile",
        displayName: "GOAT 2",
        urlScheme: "goat2",
        keychainAccessGroup: "\(appleTeamID).si.goat.goat2.mobile",
        appGroupIdentifier: "group.si.goat.goat2.mobile",
        penChannel: .release
    )

    /// Resolves `GoatPenChannel` from an explicit `GOATPenChannel` config string or bundle ID `.dev` suffix.
    public static func resolvePenChannel(
        explicitChannel: String?,
        bundleIdentifier: String
    ) -> GoatPenChannel {
        if let normalized = explicitChannel?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
           let parsed = GoatPenChannel(rawValue: normalized) {
            return parsed
        }
        return bundleIdentifier.hasSuffix(".dev") ? .dev : .release
    }

    /// Loads identity from an Info.plist dictionary (defaulting to `Bundle.main`).
    public static func from(infoDictionary: [String: Any]?, bundleIdentifier: String? = nil) -> GoatAppIdentity {
        let resolvedBundleID = (bundleIdentifier?.isEmpty == false ? bundleIdentifier : nil)
            ?? (infoDictionary?["CFBundleIdentifier"] as? String)
            ?? preview.bundleIdentifier

        let channel = resolvePenChannel(
            explicitChannel: infoDictionary?["GOATPenChannel"] as? String,
            bundleIdentifier: resolvedBundleID
        )

        let defaultTemplate: GoatAppIdentity
        if resolvedBundleID == productionCutover.bundleIdentifier {
            defaultTemplate = .productionCutover
        } else if channel == .dev {
            defaultTemplate = .dev
        } else {
            defaultTemplate = .preview
        }

        let displayName = nonEmptyString(infoDictionary?["CFBundleDisplayName"]) ?? defaultTemplate.displayName
        let urlScheme = nonEmptyString(infoDictionary?["GOATURLScheme"]) ?? defaultTemplate.urlScheme
        let keychainGroup = nonEmptyString(infoDictionary?["GOATKeychainAccessGroup"])
            ?? "\(appleTeamID).\(resolvedBundleID)"
        let appGroup = nonEmptyString(infoDictionary?["GOATAppGroupIdentifier"])
            ?? "group.\(resolvedBundleID)"

        return GoatAppIdentity(
            bundleIdentifier: resolvedBundleID,
            displayName: displayName,
            urlScheme: urlScheme,
            keychainAccessGroup: keychainGroup,
            appGroupIdentifier: appGroup,
            penChannel: channel
        )
    }

    public static func current() -> GoatAppIdentity {
        from(infoDictionary: Bundle.main.infoDictionary, bundleIdentifier: Bundle.main.bundleIdentifier)
    }

    private static func nonEmptyString(_ raw: Any?) -> String? {
        guard let value = raw as? String else { return nil }
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.hasPrefix("$(") else { return nil }
        return trimmed
    }
}

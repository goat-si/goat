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
/// `GOAT2NativeDev` (dev), `GOAT2DevCutover` (`si.goat.goat2.mobile.dev`), and `GOAT2ProductionCutover`
/// (`si.goat.goat2.mobile`) share one codebase with strict Keychain and Pen channel isolation.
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

    public static let devCutover = GoatAppIdentity(
        bundleIdentifier: "si.goat.goat2.mobile.dev",
        displayName: "GOAT 2 Dev",
        urlScheme: "goat2-dev",
        keychainAccessGroup: "\(appleTeamID).si.goat.goat2.mobile.dev",
        appGroupIdentifier: "group.si.goat.goat2.mobile.dev",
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
    /// Cutover bundle identifiers are strictly channel-locked so a production cutover build can never talk
    /// to a dev Pen channel and a dev cutover build can never talk to a release Pen channel.
    public static func resolvePenChannel(
        explicitChannel: String?,
        bundleIdentifier: String
    ) -> GoatPenChannel {
        let normalizedBundleID = bundleIdentifier.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if normalizedBundleID == productionCutover.bundleIdentifier {
            return .release
        }
        if normalizedBundleID == devCutover.bundleIdentifier {
            return .dev
        }
        if let normalized = explicitChannel?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
           let parsed = GoatPenChannel(rawValue: normalized) {
            return parsed
        }
        return normalizedBundleID.hasSuffix(".dev") ? .dev : .release
    }

    /// Loads identity from an Info.plist dictionary (defaulting to `Bundle.main`).
    public static func from(infoDictionary: [String: Any]?, bundleIdentifier: String? = nil) -> GoatAppIdentity {
        let resolvedBundleID = nonEmptyString(bundleIdentifier)
            ?? nonEmptyString(infoDictionary?["CFBundleIdentifier"])
            ?? preview.bundleIdentifier
        let normalizedBundleID = resolvedBundleID.lowercased()

        let channel = resolvePenChannel(
            explicitChannel: infoDictionary?["GOATPenChannel"] as? String,
            bundleIdentifier: normalizedBundleID
        )

        let defaultTemplate: GoatAppIdentity
        if normalizedBundleID == productionCutover.bundleIdentifier {
            defaultTemplate = .productionCutover
        } else if normalizedBundleID == devCutover.bundleIdentifier {
            defaultTemplate = .devCutover
        } else if channel == .dev {
            defaultTemplate = .dev
        } else {
            defaultTemplate = .preview
        }

        let displayName = nonEmptyString(infoDictionary?["CFBundleDisplayName"]) ?? defaultTemplate.displayName
        let urlScheme = resolvedURLScheme(
            infoDictionary: infoDictionary,
            fallback: defaultTemplate.urlScheme
        )
        let keychainGroup = normalizedKeychainAccessGroup(
            infoDictionary?["GOATKeychainAccessGroup"],
            bundleIdentifier: resolvedBundleID
        )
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

    private static func normalizedKeychainAccessGroup(_ raw: Any?, bundleIdentifier: String) -> String {
        let defaultGroup = "\(appleTeamID).\(bundleIdentifier)"
        guard let candidate = nonEmptyString(raw) else { return defaultGroup }
        if candidate.lowercased() == bundleIdentifier.lowercased()
            || candidate.hasPrefix(".")
            || candidate.contains("$(")
        {
            return defaultGroup
        }
        return candidate
    }

    private static func resolvedURLScheme(infoDictionary: [String: Any]?, fallback: String) -> String {
        if let explicit = nonEmptyString(infoDictionary?["GOATURLScheme"]) {
            return explicit.lowercased()
        }
        if let legacy = nonEmptyString(infoDictionary?["GOATAppURLScheme"]) {
            return legacy.lowercased()
        }
        if let urlTypes = infoDictionary?["CFBundleURLTypes"] as? [[String: Any]] {
            for entry in urlTypes {
                guard let schemes = entry["CFBundleURLSchemes"] as? [String] else { continue }
                for raw in schemes {
                    if let scheme = nonEmptyString(raw) {
                        return scheme.lowercased()
                    }
                }
            }
        }
        return fallback.lowercased()
    }

    private static func nonEmptyString(_ raw: Any?) -> String? {
        guard let value = raw as? String else { return nil }
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains("$(") else { return nil }
        return trimmed
    }
}

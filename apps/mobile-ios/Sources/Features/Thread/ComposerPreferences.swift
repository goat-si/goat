import Foundation

/// Return-key behaviour of the composer. RN `composerEnterBehavior.ts:1-3`: `send` (default) or `newline`.
extension ComposerEnterBehavior {
    public static let `default`: Self = .send
}

/// Device preferences the composer reads. RN keeps them in one JSON blob under `goat.preferences`
/// (`mobile-preferences.ts:35,159-160`); the composer never writes it (Settings lanes own that).
public struct ComposerPreferences: Sendable, Equatable {
    public static let storageKey = "goat.preferences"
    public static let `default` = ComposerPreferences(followUpBehavior: .default, enterBehavior: .default)

    public var followUpBehavior: ComposerFollowUpBehavior
    public var enterBehavior: ComposerEnterBehavior

    public init(followUpBehavior: ComposerFollowUpBehavior, enterBehavior: ComposerEnterBehavior) {
        self.followUpBehavior = followUpBehavior
        self.enterBehavior = enterBehavior
    }

    /// Unknown or missing values fall back to the RN defaults (steer, send).
    public static func decode(jsonData: Data?) -> ComposerPreferences {
        guard let jsonData,
              let object = try? JSONSerialization.jsonObject(with: jsonData) as? [String: Any] else {
            return .default
        }
        return ComposerPreferences(
            followUpBehavior: (object["followUpBehavior"] as? String).flatMap(ComposerFollowUpBehavior.init(rawValue:))
                ?? .default,
            enterBehavior: (object["composerEnterBehavior"] as? String).flatMap(ComposerEnterBehavior.init(rawValue:))
                ?? .default
        )
    }

    public static func load(from defaults: UserDefaults = .standard) -> ComposerPreferences {
        let data = defaults.data(forKey: storageKey) ?? defaults.string(forKey: storageKey).map { Data($0.utf8) }
        return decode(jsonData: data)
    }
}


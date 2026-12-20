import Foundation

/// RN goatBotRef (mobile-preferences.ts:129, ChannelBotRef): the GOAT Bot this device saved, on its computer.
public struct SettingsGoatBotRef: Equatable, Sendable {
    public var environmentId: String
    public var projectId: String
    public var threadId: String

    public init(environmentId: String, projectId: String, threadId: String) {
        self.environmentId = environmentId
        self.projectId = projectId
        self.threadId = threadId
    }

    init?(jsonObject value: Any?) {
        guard let object = value as? [String: Any],
              let environmentId = object["environmentId"] as? String, !environmentId.isEmpty,
              let projectId = object["projectId"] as? String, !projectId.isEmpty,
              let threadId = object["threadId"] as? String, !threadId.isEmpty else { return nil }
        self.init(environmentId: environmentId, projectId: projectId, threadId: threadId)
    }

    var jsonObject: [String: Any] {
        ["environmentId": environmentId, "projectId": projectId, "threadId": threadId]
    }
}

/// The GOAT Bot computer this device chose, as RN mobileGoatBotSelection (goatBotHomeMode.ts:54-64) reads it: a pick
/// on another computer hides the saved bot; a pick on the saved bot's own computer keeps the bot.
public struct GoatBotDeviceSelection: Equatable, Sendable {
    public let botEnvironmentID: String?
    public let pickedEnvironmentID: String?
    public let botRef: SettingsGoatBotRef?

    public static let none = GoatBotDeviceSelection(botEnvironmentID: nil, pickedEnvironmentID: nil)

    public init(botEnvironmentID: String?, pickedEnvironmentID: String?, botRef: SettingsGoatBotRef? = nil) {
        self.botEnvironmentID = botEnvironmentID
        self.pickedEnvironmentID = pickedEnvironmentID
        self.botRef = botRef
    }

    /// The computer that owns GOAT Bot on hosts without Home claims: the saved bot's, else the picked one.
    public var chosenEnvironmentID: String? { botEnvironmentID ?? pickedEnvironmentID }

    /// Reads the selection from the stored preference document (goat.preferences). The client only reads it;
    /// SettingsPreferences.update is the one writer, so its cached document never loses a write.
    public static func read(from storage: any SettingsPreferenceStorage) -> GoatBotDeviceSelection {
        guard let data = storage.loadData(),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return .none }
        return SettingsPreferenceDocument(jsonObject: object).goatBotSelection
    }
}

extension SettingsPreferenceDocument {
    public var goatBotSelection: GoatBotDeviceSelection {
        let botEnvironmentID = goatBotRef?.environmentId
        guard let picked = goatBotEnvironmentId, picked != botEnvironmentID else {
            return GoatBotDeviceSelection(botEnvironmentID: botEnvironmentID, pickedEnvironmentID: nil, botRef: goatBotRef)
        }
        return GoatBotDeviceSelection(botEnvironmentID: nil, pickedEnvironmentID: picked)
    }
}

import Foundation

/// P7T1a-13: the GoatBot route a roster tap opens (RN openBotEntry, BotsTabScreen.tsx:495-510). The main bot opens
/// with no id; a member opens by id, and a member with no session thread also names the roster's machine.
public enum BotsOpenRouting {
    public static func goatBotRoute(kind: BotRosterKind, botID: String, hasSessionThread: Bool, rosterMachineID: String?) -> GoatRoute {
        guard kind == .member else { return .goatBot(botId: nil) }
        return .goatBot(botId: botID, rosterEnvironmentId: hasSessionThread ? nil : rosterMachineID)
    }
}

/// What the person is looking at, compared before a late create answer opens anything (RN
/// `whereNow(navigation) === tapped`, BotsTabScreen.tsx:653-667). Retained tabs stay mounted, so being mounted
/// is not enough.
public struct BotsScreenLocation: Equatable {
    public let slot: WorkspaceSlot
    public let path: [GoatRoute]
    public let presentationIDs: [UUID]

    @MainActor
    public init(_ navigator: GoatNavigator) {
        slot = navigator.activeSlot
        path = navigator.path
        presentationIDs = navigator.presentations.map(\.id)
    }
}

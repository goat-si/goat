import Foundation

/// Fields from `SecretRequestCard.tsx`. `declined` is the text Decline action.
public struct InboxSecretSubmission: Sendable, Equatable {
    public let value: String?
    public let username: String?
    public let password: String?
    public let authenticatorKey: String?
    /// RN `SecretRequestCard` CARD_FIELDS values keyed by field id (number, expiryMonth, expiryYear, cvc, name).
    public let card: [String: String]
    public let declined: Bool

    public init(
        value: String? = nil,
        username: String? = nil,
        password: String? = nil,
        authenticatorKey: String? = nil,
        card: [String: String] = [:],
        declined: Bool = false
    ) {
        self.value = value
        self.username = username
        self.password = password
        self.authenticatorKey = authenticatorKey
        self.card = card
        self.declined = declined
    }
}

public enum InboxHandoffResponse: String, Sendable, Equatable {
    case review
    case complete
    case decline
    case cancel
}

/// Destinations and client calls the Inbox tab does not own.
/// Missing calls throw `GoatCoreError.coreBindingNotAttached` instead of inventing a result.
public struct InboxRoutes {
    public var openDecisionInbox: (@MainActor () -> Void)?
    public var openMachines: (@MainActor () -> Void)?
    public var openAddEnvironment: (@MainActor () -> Void)?
    /// Whether Add Environment has a registered screen; the empty machine pill is disabled until it does.
    public var addEnvironmentAvailable: @MainActor () -> Bool = { true }
    public var openThread: @MainActor (String, String?) -> Void
    /// Opens a thread a request links to: the link, then the computer and the thread that asked. The link may name another computer.
    var openLinkedThread: (@MainActor (String, String, String) -> Void)?
    /// Opens a file a request names, in the folder of the thread that asked. Nil draws such a link without a tap.
    var openFile: (@MainActor (GoatThreadRef) -> (@MainActor @Sendable (String, Int?) -> Void)?)?
    public var machineFilterID: @MainActor () -> String?
    /// True when machineFilterID is the Machines sheet's shared selection: its nil means All machines
    /// (InboxTabScreen.tsx:430), not "use the tab's own filter".
    public var machineFilterIsShared = false
    /// Who answers in a thread, for the question before an answer goes there.
    var aiProvider: (@MainActor (_ threadID: String, _ computerID: String) async -> ThreadAIProvider?)?
    /// Clears the active machine filter back to All machines (used by Inbox no-match recovery).
    public var clearMachineFilter: (@MainActor () -> Void)?
    /// Sends a question request's answers keyed by question id (RN InboxTabScreen.tsx:1192,1541 through
    /// `answerDecision(decisionID:answers:)`). The answer controls are shown only when it is set.
    public var answerUserInput: (@MainActor (String, [String: ThreadUserInputAnswer]) async throws -> Void)?
    /// Nil until the client can answer a secret request (RN SecretRequestCard.tsx:106). The fields, Save securely
    /// and Decline are shown only when it is set.
    public var answerSecretRequest: (@MainActor (String, InboxSecretSubmission) async throws -> Void)?
    /// Nil until the client can open a handoff and return `HandoffHuman` instructions
    /// (RN `serverEnvironment.openHandoff`, HumanHandoffCard.tsx:218).
    public var openHandoff: (@MainActor (String) async throws -> InboxHandoffHuman)?
    /// Nil until the client can respond to a handoff (RN HumanHandoffCard.tsx:337,432,440). Review request, Decline
    /// and Cancel request are shown only when it is set.
    public var respondHandoff: (@MainActor (String, InboxHandoffResponse) async throws -> Void)?

    public init(
        openDecisionInbox: (@MainActor () -> Void)?,
        openMachines: (@MainActor () -> Void)?,
        openAddEnvironment: (@MainActor () -> Void)?,
        openThread: @escaping @MainActor (String, String?) -> Void,
        machineFilterID: @escaping @MainActor () -> String?,
        answerUserInput: (@MainActor (String, [String: ThreadUserInputAnswer]) async throws -> Void)?,
        answerSecretRequest: (@MainActor (String, InboxSecretSubmission) async throws -> Void)?,
        respondHandoff: (@MainActor (String, InboxHandoffResponse) async throws -> Void)?,
        openHandoff: (@MainActor (String) async throws -> InboxHandoffHuman)? = nil
    ) {
        self.openDecisionInbox = openDecisionInbox
        self.openMachines = openMachines
        self.openAddEnvironment = openAddEnvironment
        self.openThread = openThread
        self.machineFilterID = machineFilterID
        self.answerUserInput = answerUserInput
        self.answerSecretRequest = answerSecretRequest
        self.respondHandoff = respondHandoff
        self.openHandoff = openHandoff
    }

    /// Routes through the app navigator; a route opens only once its screen is registered (`GoatNavigator.canOpen`):
    /// - clock: RN `navigation.navigate("SettingsDecisionInbox")` (InboxTabScreen.tsx:384-387), a card push.
    /// - Add Environment: RN `openSettings(navigation, "SettingsEnvironmentNew")` (InboxTabScreen.tsx:917,1609);
    ///   no other screen stands in, the control is disabled until that page is registered.
    /// - The machine pill keeps the trunk's Machines sheet flag until the fleet sheet replaces it.
    @MainActor
    public static func workspaceDefault(_ workspace: WorkspaceViewModel) -> InboxRoutes {
        let navigator = workspace.navigator
        var routes = InboxRoutes(
            openDecisionInbox: {
                guard navigator.canOpen(.settingsDecisionInbox),
                      let route = GoatRoute.settingsPageRoute(.settingsDecisionInbox) else { return }
                navigator.navigate(route)
            },
            openMachines: { workspace.isMachinePickerPresented = true },
            openAddEnvironment: {
                guard navigator.canOpen(.settingsEnvironmentNew),
                      let route = GoatRoute.settingsPageRoute(.settingsEnvironmentNew) else { return }
                navigator.openSettings(route)
            },
            openThread: { threadID, machineID in
                // RN opens the request's own thread ref (item.ref). WorkspaceViewModel.openThread swaps a machine id
                // it does not list for another machine holding the same thread id, so the scoped ref goes straight
                // to the navigator.
                guard let machineID, !machineID.isEmpty else {
                    workspace.openThread(id: threadID)
                    return
                }
                navigator.selectDetail(.thread(.existing(GoatThreadRef(environmentId: machineID, threadId: threadID))))
            },
            machineFilterID: { workspace.fleetUI.selectedEnvironmentId },
            answerUserInput: { decisionID, answers in
                try await workspace.client.answerDecision(decisionID: decisionID, answers: answers)
            },
            answerSecretRequest: { decisionID, submission in
                try await workspace.client.answerSecretRequest(decisionID: decisionID, submission: submission)
            },
            respondHandoff: { decisionID, response in
                try await workspace.client.respondHandoff(decisionID: decisionID, response: response)
            },
            openHandoff: { decisionID in
                try await workspace.client.openHandoff(decisionID: decisionID)
            }
        )
        routes.addEnvironmentAvailable = { navigator.canOpen(.settingsEnvironmentNew) }
        routes.openLinkedThread = { workspace.openLinkedThread(threadID: $0, currentEnvironmentID: $1, currentThreadID: $2) }
        routes.openFile = { ThreadFeedNavigation.openFile(navigator: navigator, thread: $0) }
        routes.aiProvider = { await ThreadAIProvider.find(threadID: $0, computerID: $1, client: workspace.client) }
        routes.machineFilterIsShared = true
        routes.clearMachineFilter = { workspace.fleetUI.recordPick(nil, from: .inbox) }
        return routes
    }
}

/// The machine Inbox filters on: the shared selection when the routes carry it (nil = All machines), else the
/// route's override, else the tab's own choice.
@MainActor
public func inboxMachineFilter(routes: InboxRoutes, localSelection: String?) -> String? {
    if routes.machineFilterIsShared { return routes.machineFilterID() }
    return routes.machineFilterID() ?? localSelection
}

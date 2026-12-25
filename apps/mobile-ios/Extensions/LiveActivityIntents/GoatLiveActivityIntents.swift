// The buttons of the Live Activity. This file is compiled into the app and into the widget extension: the extension draws the
// buttons, and the system runs the intent in the app. GOAT_WIDGET_EXTENSION marks the extension, which has no app core.

#if canImport(AppIntents) && os(iOS)
import AppIntents
#if !GOAT_WIDGET_EXTENSION
import GoatMobileiOSCore
#endif

/// Answers the one request that the card shows.
struct GoatAnswerApprovalIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Answer a request"
    static let isDiscoverable = false
    /// The phone has to be unlocked, as for the buttons of a notification.
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    @Parameter(title: "Computer") var environmentID: String
    @Parameter(title: "Thread") var threadID: String
    @Parameter(title: "Request") var itemID: String
    @Parameter(title: "Text") var shownText: String
    @Parameter(title: "Approve") var approve: Bool

    init() {}

    init(environmentID: String, threadID: String, itemID: String, shownText: String, approve: Bool) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.itemID = itemID
        self.shownText = shownText
        self.approve = approve
    }

    func perform() async throws -> some IntentResult {
        #if !GOAT_WIDGET_EXTENSION
        await LiveActivityActionCenter.shared.perform(.answer(
            environmentID: environmentID, threadID: threadID,
            shown: AgentActivityApproval(itemID: itemID, text: shownText), approve: approve
        ))
        #endif
        return .result()
    }
}

/// Stops the run that the card shows.
struct GoatStopRunIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Stop a run"
    static let isDiscoverable = false
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    @Parameter(title: "Computer") var environmentID: String
    @Parameter(title: "Thread") var threadID: String
    @Parameter(title: "Run") var runID: String

    init() {}

    init(environmentID: String, threadID: String, runID: String) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.runID = runID
    }

    func perform() async throws -> some IntentResult {
        #if !GOAT_WIDGET_EXTENSION
        await LiveActivityActionCenter.shared.perform(.stop(environmentID: environmentID, threadID: threadID, runID: runID))
        #endif
        return .result()
    }
}
#endif

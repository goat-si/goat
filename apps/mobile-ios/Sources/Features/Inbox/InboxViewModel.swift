import Foundation
import Observation
#if canImport(GoatClientCore)
import GoatClientCore
#endif
#if os(iOS)
import UIKit
#endif

/// Inbox presentation for RN `InboxTabScreen.tsx`: kind filters, one open row, staged approval undo.
@Observable
@MainActor
public final class InboxViewModel {
    public var viewMode: InboxViewMode = .grouped
    public var kindFilter: InboxKindFilter = .all
    public var selectedMachineID: String?
    public var searchQuery = ""
    public var isSearching: Bool { !searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    public var focusIndex: Int = 0
    /// The one open row. A secret form or opened handoff that closes drops transient state: RN unmounts
    /// the card with the row (InboxTabScreen.tsx:1359-1586).
    public var expandedItemID: String? {
        didSet {
            if let previous = oldValue, previous != expandedItemID {
                clearSecretDrafts(itemID: previous)
                invalidateHandoff(itemID: previous)
            }
        }
    }
    public var decisionOptionIDs: [String: String] = [:]
    public var questionSelections: [String: Set<String>] = [:]
    public var customAnswers: [String: String] = [:]
    public var secretValues: [String: String] = [:]
    public var secretUsernames: [String: String] = [:]
    public var secretPasswords: [String: String] = [:]
    public var secretAuthenticators: [String: String] = [:]
    /// Card field drafts keyed by item id, then RN CARD_FIELDS id.
    public var secretCardFields: [String: [String: String]] = [:]
    /// Opened `HandoffHuman` instructions keyed by item id (RN `HumanHandoffCard` `human` state).
    public private(set) var openedHandoffs: [String: InboxHandoffHuman] = [:]
    /// Per-item generation counter guarding in-flight `openHandoff` against collapse / Focus advance / hide races.
    @ObservationIgnored private var handoffLifetimeGenerations: [String: UInt64] = [:]
    public private(set) var inFlightItemIDs: Set<String> = []
    public private(set) var actionErrorMessage: String?
    public private(set) var itemErrors: [String: String] = [:]

    /// The requests read from their threads, by item id.
    var loadedRequests: [String: InboxLoadedRequest] = [:]
    /// How far each request is, by item id. Every answer goes through it.
    var requestStates: [String: InboxRequestState] = [:]
    /// The newest row of each item that a card asked for.
    @ObservationIgnored var requestRows: [String: FfiInboxRow] = [:]
    /// Items whose thread could not be read the last time.
    var unreadableRequests: Set<String> = []
    /// Counts up to read a request again.
    var requestReloads: [String: Int] = [:]
    var accessRevision = 0
    @ObservationIgnored var refusals: InboxRefusalObserver?
    @ObservationIgnored var requestLoadTokens: [String: UUID] = [:]

    public let staged: InboxStagedApprovals
    public private(set) var activitySummary: ThreadActivitySummarySnapshot = .empty
    @ObservationIgnored private let threadSessionBridge: RustThreadSessionBridge

    public init(
        scheduler: any InboxUndoScheduling = TaskInboxUndoScheduler(),
        threadSessionBridge: RustThreadSessionBridge = .shared
    ) {
        self.staged = InboxStagedApprovals(scheduler: scheduler)
        self.threadSessionBridge = threadSessionBridge
    }

    @discardableResult
    public func syncActivityItems(
        _ items: [InboxDecisionItem],
        machines: [MachineSummary] = [],
        nowMs: UInt64 = UInt64(max(0, (Date().timeIntervalSince1970 * 1000.0).rounded()))
    ) -> ThreadActivitySummarySnapshot {
        let liveItems = inboxLiveItems(items, machines: machines)
        let summary = threadSessionBridge.syncInboxItems(liveItems, nowMs: nowMs)
        activitySummary = summary
        return summary
    }

    /// Connected-host Inbox `needsYouCount` (`S3-02`): excludes offline/disconnected hosts and
    /// parent-routed items, plus any clamped/unlisted approvals.
    public func needsYouCount(
        items: [InboxDecisionItem],
        machines: [MachineSummary],
        unlistedApprovals: Int = 0
    ) -> Int {
        inboxNeedsYouCount(items: items, machines: machines, unlistedApprovals: unlistedApprovals)
    }

    public enum InboxThreadOpenResolution: Sendable, Equatable {
        case resolved(threadID: String, machineID: String?)
    }

    /// The thread a request opens, on the request's own machine (RN opens `item.ref`).
    /// For hub-relayed `goat2-remote:` thread IDs, routes via the encoded hub transport environment
    /// so `resolveReadPageTarget` dials the hub with `machine: { nodeId }` even if `fleetPeer` is absent.
    public func resolveThreadOpen(
        for item: InboxDecisionItem,
        in snapshot: WorkspaceSnapshot?
    ) -> InboxThreadOpenResolution {
        let route = Self.threadRoute(of: item)
        return .resolved(threadID: route.threadID, machineID: route.machineID)
    }

    nonisolated static func threadRoute(of item: InboxDecisionItem) -> (threadID: String, machineID: String) {
        if inboxDecodeRemoteThreadComponents(from: item.threadID) != nil,
           let transportEnv = HostScopedThreadID.environmentID(from: item.threadID),
           !transportEnv.isEmpty {
            return (item.threadID, transportEnv)
        }
        return (item.threadID, item.machineID)
    }

    public func reportActionError(_ message: String) {
        actionErrorMessage = message
    }

    public func reportItemError(_ message: String, for itemID: String) {
        itemErrors[itemID] = message
    }

    private func invalidateHandoff(itemID: String) {
        handoffLifetimeGenerations[itemID, default: 0] &+= 1
        openedHandoffs[itemID] = nil
    }

    func dropHandoff(itemID: String) { if openedHandoffs[itemID] != nil { invalidateHandoff(itemID: itemID) } }

    private func invalidateAllHandoffs() {
        let activeIDs = Set(openedHandoffs.keys).union(inFlightItemIDs).union(handoffLifetimeGenerations.keys)
        for itemID in activeIDs {
            handoffLifetimeGenerations[itemID, default: 0] &+= 1
        }
        openedHandoffs.removeAll()
    }

    /// The machine a request belongs to: always its own machine id (L8-10). The snapshot is not consulted, so a thread
    /// id shared by two hosts or two machines with one name never move a request.
    public func resolvedMachineID(
        for item: InboxDecisionItem,
        in snapshot: WorkspaceSnapshot?
    ) -> String? {
        item.machineID
    }

    public func filteredItems(
        from items: [InboxDecisionItem],
        in snapshot: WorkspaceSnapshot? = nil
    ) -> [InboxDecisionItem] {
        let liveItems = snapshot.map { inboxLiveItems(items, machines: $0.machines) } ?? items
        return liveItems.filter { matchesMachineAndKind($0, in: snapshot) }
    }

    public func matchesMachineAndKind(
        _ item: InboxDecisionItem,
        in snapshot: WorkspaceSnapshot? = nil
    ) -> Bool {
        if let snapshot,
           let status = snapshot.machines.first(where: { $0.id == item.machineID })?.status,
           inboxMachineIsOffline(status) {
            return false
        }
        if let selectedMachineID, !selectedMachineID.isEmpty {
            guard resolvedMachineID(for: item, in: snapshot) == selectedMachineID else {
                return false
            }
        }
        return kindFilter.matches(item.kind)
    }

    /// The Focus item walks the whole queue, and its position and total count the whole queue, not the filtered
    /// rows (RN `current`, `position` and `queue.length`, InboxTabScreen.tsx:1086-1088,1209-1215). The view shows it
    /// only when it matches the filters (`currentMatchesFilters`, :773-778).
    /// The first request at or after the focus position that the filters show, so Focus never goes blank while
    /// filtered requests remain. Position and total count the whole queue.
    public func focusedItem(
        in queue: [InboxDecisionItem],
        matching shows: (InboxDecisionItem) -> Bool = { _ in true }
    ) -> (item: InboxDecisionItem, position: Int, total: Int)? {
        guard !queue.isEmpty else { return nil }
        for offset in 0..<queue.count {
            let index = (focusIndex + offset) % queue.count
            if shows(queue[index]) {
                return (queue[index], index + 1, queue.count)
            }
        }
        return nil
    }

    /// RN `skip`: Next moves past the request on screen to the following one the filters show.
    public func advanceFocus(
        in queue: [InboxDecisionItem],
        matching shows: (InboxDecisionItem) -> Bool = { _ in true }
    ) {
        guard !queue.isEmpty else { return }
        let current = focusedItem(in: queue, matching: shows)?.position ?? focusIndex + 1
        let previousID = focusedItem(in: queue, matching: shows)?.item.id
        focusIndex = current % queue.count
        if let previousID {
            clearSecretDrafts(itemID: previousID)
            invalidateHandoff(itemID: previousID)
        }
    }

    /// RN unmounts the inbox body when it is hidden (InboxTabScreen.tsx:392-404): staged decisions commit and
    /// anything typed into a secret form or opened handoff is dropped.
    public func inboxHidden() async {
        for itemID in Set(secretValues.keys).union(secretUsernames.keys).union(secretPasswords.keys)
            .union(secretAuthenticators.keys).union(secretCardFields.keys) {
            clearSecretDrafts(itemID: itemID)
        }
        invalidateAllHandoffs()
        await flushStaged()
    }

    /// Question drafts belong to one request (RN keeps drafts for the current request, PendingUserInputBody.tsx:123-125),
    /// so two requests that reuse a question id never share an answer.
    public static func draftKey(itemID: String, questionID: String) -> String {
        itemID + "\u{1F}" + questionID
    }

    /// RN `secretRequestAnswerInput` validity for Save securely (SecretRequestCard.tsx:288-304).
    public func canSaveSecret(_ item: InboxDecisionItem) -> Bool {
        func filled(_ value: String?) -> Bool {
            !(value ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
        switch item.secret?.requestKind {
        case .login:
            return filled(secretUsernames[item.id]) && filled(secretPasswords[item.id])
        case .card:
            return Self.cardIsValid(secretCardFields[item.id] ?? [:])
        default:
            return filled(secretValues[item.id])
        }
    }

    /// RN `normalizeCardDetails` (packages/contracts/src/secretRequest.ts:16-27): 12-19 digits once spaces and
    /// dashes are removed, month 1-12, a 2- or 4-digit year, a 3- or 4-digit CVC and a name.
    public nonisolated static func cardIsValid(_ card: [String: String]) -> Bool {
        func matches(_ value: String?, _ pattern: String) -> Bool {
            guard let value else { return false }
            return value.range(of: pattern, options: .regularExpression) != nil
        }
        let number = (card["number"] ?? "").replacingOccurrences(of: " ", with: "").replacingOccurrences(of: "-", with: "")
        return matches(number, "^[0-9]{12,19}$")
            && matches(card["expiryMonth"], "^(0?[1-9]|1[0-2])$")
            && matches(card["expiryYear"], "^([0-9]{2}|[0-9]{4})$")
            && matches(card["cvc"], "^[0-9]{3,4}$")
            && matches(card["name"], "\\S")
    }

    public func clearFilters() {
        kindFilter = .all
        selectedMachineID = nil
        focusIndex = 0
    }

    public func toggleRow(_ id: String) {
        expandedItemID = expandedItemID == id ? nil : id
    }

    public var stagedUndoLabels: [String: String] { staged.undoLabels }

    public func stageApproval(
        item: InboxDecisionItem,
        action: InboxDecisionAction,
        queue: [InboxDecisionItem],
        client: any GoatCoreClientProtocol,
        shown: String? = nil,
        onCommitted: @escaping @MainActor () async -> Void = {}
    ) {
        guard item.canOperate && !item.isPaused && item.approval?.isLive != false else { return }
        // The answer goes to the request on screen now, whatever the item id names when the undo time ends. Another choice for a
        // staged request takes the place of the first one.
        if stagedUndoLabels[item.id] != nil { reopenRequest(itemID: item.id) }
        guard let answerID = beginAnswer(for: item, shown: shown, client: client) else { return }
        itemErrors[item.id] = nil
        #if os(iOS)
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        #endif
        staged.stage(item: item, action: action, queue: queue) { [weak self, client] itemID, stagedAction in
            do {
                try await client.resolveDecision(decisionID: answerID, action: stagedAction)
                self?.noteAnswered(item, keepsOpen: false)
                await onCommitted()
            } catch {
                self?.noteAnswerFailed(itemID: itemID, error)
                self?.itemErrors[itemID] = error.localizedDescription
                self?.actionErrorMessage = error.localizedDescription
            }
        }
        expandedItemID = staged.expandedID
    }

    public func undoStaged(itemID: String) {
        // A late tap changes nothing: the answer is on its way.
        guard stagedUndoLabels[itemID] != nil else { return }
        staged.undo(itemID: itemID)
        reopenRequest(itemID: itemID)
        expandedItemID = staged.expandedID
    }

    /// Focus view approvals answer at once (RN `PendingApprovalCard` respond, `InboxTabScreen.tsx:1143-1149`);
    /// only the grouped accordion stages with undo.
    public func respondApprovalNow(
        item: InboxDecisionItem,
        action: InboxDecisionAction,
        client: any GoatCoreClientProtocol,
        shown: String? = nil
    ) async -> Bool {
        guard item.canOperate && !item.isPaused else { return false }
        return await perform(item, shown: shown, client: client) { id in
            try await client.resolveDecision(decisionID: id, action: action)
        }
    }

    public func flushStaged() async {
        await staged.flush()
    }

    public func submitDecision(
        item: InboxDecisionItem,
        using client: any GoatCoreClientProtocol,
        shown: String? = nil
    ) async -> Bool {
        guard item.canOperate && !item.isPaused else { return false }
        let optionID = decisionOptionIDs[item.id] ?? item.decision?.recommendedOptionID
        guard let optionID, !optionID.isEmpty else {
            itemErrors[item.id] = GoatL10n.sourceText("Choose an option before submitting.")
            return false
        }
        return await perform(item, shown: shown, client: client) { id in
            try await client.answerDecision(decisionID: id, answer: optionID)
        }
    }

    public func submitAnswers(
        item: InboxDecisionItem,
        routes: InboxRoutes,
        shown: String? = nil
    ) async -> Bool {
        guard item.canOperate && !item.isPaused else { return false }
        guard let answers = inboxAnswerPayload(for: item, selections: questionSelections, customAnswers: customAnswers) else {
            itemErrors[item.id] = GoatL10n.sourceText("Choose or type an answer before submitting.")
            return false
        }
        guard let answerUserInput = routes.answerUserInput,
              SecretAnswerText.allows(answers, in: SecretAnswerText.scope(item.id, in: "inbox")),
              await agreesToAIData(item, routes: routes) else { return false }
        let sent = await perform(item, shown: shown) { id in
            try await answerUserInput(id, answers)
        }
        if sent {
            for question in item.questions {
                let key = Self.draftKey(itemID: item.id, questionID: question.id)
                questionSelections[key] = nil
                customAnswers[key] = nil
            }
        }
        return sent
    }

    /// The provider of the thread that asked. The computer is asked for it, and named alone when it does not know.
    private func agreesToAIData(_ item: InboxDecisionItem, routes: InboxRoutes) async -> Bool {
        let gate = AIDataConsentGate.shared
        guard gate.isRequired else { return true }
        let found = await routes.aiProvider?(item.threadID, item.machineID)
        let recipient = found?.recipient ?? AIDataRecipient(
            computerID: item.machineID, computerName: GoatMachineNameDirectory.shared.name(for: item.machineID), drivers: []
        )
        return await gate.confirm(recipient, in: SecretAnswerText.scope(item.id, in: "inbox"))
    }

    public func submitSecret(
        item: InboxDecisionItem,
        routes: InboxRoutes,
        declined: Bool,
        shown: String? = nil
    ) async -> Bool {
        guard item.canOperate && !item.isPaused else { return false }
        let submission = InboxSecretSubmission(
            value: secretValues[item.id],
            username: secretUsernames[item.id],
            password: secretPasswords[item.id],
            authenticatorKey: secretAuthenticators[item.id],
            card: secretCardFields[item.id] ?? [:],
            declined: declined
        )
        guard let answerSecretRequest = routes.answerSecretRequest else { return false }
        let sent = await perform(item, shown: shown) { id in
            try await answerSecretRequest(id, submission)
        }
        if sent {
            // RN clears every field once the reply is sent (SecretRequestCard.tsx:142-147).
            clearSecretDrafts(itemID: item.id)
        }
        return sent
    }

    /// Drops every secret draft for one request.
    public func clearSecretDrafts(itemID: String) {
        secretValues[itemID] = nil
        secretUsernames[itemID] = nil
        secretPasswords[itemID] = nil
        secretAuthenticators[itemID] = nil
        secretCardFields[itemID] = nil
    }

    /// Step 1 of RN `HumanHandoffCard` (`act("opened")`): runs `handoff_take_over` and stores
    /// the returned `HandoffHuman` instructions so the user can inspect them and complete the step.
    @discardableResult
    public func openHandoff(
        item: InboxDecisionItem,
        routes: InboxRoutes,
        shown: String? = nil
    ) async -> InboxHandoffHuman? {
        guard item.canOperate && !item.isPaused else { return nil }
        guard routes.openHandoff != nil || routes.respondHandoff != nil else { return nil }
        guard !inFlightItemIDs.contains(item.id) else { return nil }
        guard let answerID = beginAnswer(for: item, shown: shown) else { return nil }
        let generation = handoffLifetimeGenerations[item.id] ?? 0
        inFlightItemIDs.insert(item.id)
        itemErrors[item.id] = nil
        actionErrorMessage = nil
        defer { inFlightItemIDs.remove(item.id) }
        do {
            let human: InboxHandoffHuman
            if let openHandoff = routes.openHandoff {
                human = try await openHandoff(answerID)
            } else if let respondHandoff = routes.respondHandoff {
                try await respondHandoff(answerID, .review)
                human = InboxHandoffHuman(location: item.handoff?.location ?? InboxHandoffHuman.defaultLocation)
            } else {
                return nil
            }
            noteAnswered(item, keepsOpen: true)
            guard (handoffLifetimeGenerations[item.id] ?? 0) == generation else {
                return nil
            }
            openedHandoffs[item.id] = human
            return human
        } catch {
            noteAnswerFailed(itemID: item.id, error)
            guard (handoffLifetimeGenerations[item.id] ?? 0) == generation else {
                return nil
            }
            let message = GoatCoreError.userFacingMessage(
                for: error,
                fallback: GoatL10n.sourceText("Could not open this handoff. Check its status and your permissions.")
            )
            itemErrors[item.id] = message
            actionErrorMessage = message
            return nil
        }
    }

    public func respondHandoff(
        item: InboxDecisionItem,
        response: InboxHandoffResponse,
        routes: InboxRoutes,
        shown: String? = nil
    ) async -> Bool {
        if response == .review, routes.openHandoff != nil {
            return await openHandoff(item: item, routes: routes, shown: shown) != nil
        }
        guard item.canOperate && !item.isPaused else { return false }
        guard let respondHandoff = routes.respondHandoff else { return false }
        let generation = handoffLifetimeGenerations[item.id] ?? 0
        let succeeded = await perform(item, shown: shown, settles: response != .review) { id in
            try await respondHandoff(id, response)
        }
        if succeeded {
            if response == .review {
                guard (handoffLifetimeGenerations[item.id] ?? 0) == generation else {
                    return false
                }
                openedHandoffs[item.id] = InboxHandoffHuman(
                    location: item.handoff?.location ?? InboxHandoffHuman.defaultLocation
                )
            } else {
                invalidateHandoff(itemID: item.id)
            }
        }
        return succeeded
    }

    /// Closes an optional question without an answer.
    public func dismissQuestion(item: InboxDecisionItem, using client: any GoatCoreClientProtocol, shown: String? = nil) async -> Bool {
        guard item.canOperate && !item.isPaused else { return false }
        return await perform(item, shown: shown, client: client) { try await client.dismissDecisionQuestion(decisionID: $0) }
    }

    /// `shown` is the request the card showed (`InboxRequestAccess.requestID`). `settles` is false for a step that leaves the
    /// request open.
    private func perform(
        _ item: InboxDecisionItem, shown: String?, client: (any GoatCoreClientProtocol)? = nil, settles: Bool = true,
        operation: (String) async throws -> Void
    ) async -> Bool {
        let itemID = item.id
        guard !inFlightItemIDs.contains(itemID), let answerID = beginAnswer(for: item, shown: shown, client: client) else { return false }
        inFlightItemIDs.insert(itemID)
        itemErrors[itemID] = nil
        actionErrorMessage = nil
        defer { inFlightItemIDs.remove(itemID) }
        do {
            try await operation(answerID)
            noteAnswered(item, keepsOpen: !settles)
            return true
        } catch {
            noteAnswerFailed(itemID: itemID, error)
            itemErrors[itemID] = error.localizedDescription
            actionErrorMessage = error.localizedDescription
            return false
        }
    }
}

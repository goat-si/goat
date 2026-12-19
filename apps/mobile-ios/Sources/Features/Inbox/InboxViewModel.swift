import Foundation
import Observation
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
    public var focusIndex: Int = 0
    /// The one open row. A secret form that closes drops what was typed into it: RN unmounts the card with the
    /// row (InboxTabScreen.tsx:1359-1586), and SecretRequestCard keeps its fields in component state.
    public var expandedItemID: String? {
        didSet {
            if let previous = oldValue, previous != expandedItemID {
                clearSecretDrafts(itemID: previous)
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
    public private(set) var inFlightItemIDs: Set<String> = []
    public private(set) var actionErrorMessage: String?
    public private(set) var itemErrors: [String: String] = [:]

    public let staged: InboxStagedApprovals

    public init(scheduler: any InboxUndoScheduling = TaskInboxUndoScheduler()) {
        staged = InboxStagedApprovals(scheduler: scheduler)
    }

    public enum InboxThreadOpenResolution: Sendable, Equatable {
        case resolved(threadID: String, machineID: String?)
        case ambiguous(message: String)
    }

    public func resolveThreadOpen(
        for item: InboxDecisionItem,
        in snapshot: WorkspaceSnapshot?
    ) -> InboxThreadOpenResolution {
        let state = resolveHostState(for: item, in: snapshot)
        if let exactMachineID = state.resolved {
            return .resolved(threadID: item.threadID, machineID: exactMachineID)
        }
        if state.isAmbiguous {
            return .ambiguous(
                message: "Cannot open \"\(item.title)\" because multiple machines match thread \(item.threadID)."
            )
        }
        return .resolved(threadID: item.threadID, machineID: snapshot?.activeMachine?.id)
    }

    public func reportActionError(_ message: String) {
        actionErrorMessage = message
    }

    public func resolvedMachineID(
        for item: InboxDecisionItem,
        in snapshot: WorkspaceSnapshot?
    ) -> String? {
        resolveHostState(for: item, in: snapshot).resolved
    }

    public func filteredItems(
        from items: [InboxDecisionItem],
        in snapshot: WorkspaceSnapshot? = nil
    ) -> [InboxDecisionItem] {
        items.filter { matchesMachineAndKind($0, in: snapshot) }
    }

    public func matchesMachineAndKind(
        _ item: InboxDecisionItem,
        in snapshot: WorkspaceSnapshot? = nil
    ) -> Bool {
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
        if let previousID { clearSecretDrafts(itemID: previousID) }
    }

    /// RN unmounts the inbox body when it is hidden (InboxTabScreen.tsx:392-404): staged decisions commit and
    /// anything typed into a secret form is dropped.
    public func inboxHidden() async {
        for itemID in Set(secretValues.keys).union(secretUsernames.keys).union(secretPasswords.keys)
            .union(secretAuthenticators.keys).union(secretCardFields.keys) {
            clearSecretDrafts(itemID: itemID)
        }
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
    public static func cardIsValid(_ card: [String: String]) -> Bool {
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
        onCommitted: @escaping @MainActor () async -> Void = {}
    ) {
        #if os(iOS)
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        #endif
        staged.stage(item: item, action: action, queue: queue) { [weak self, client] itemID, stagedAction in
            do {
                try await client.resolveDecision(decisionID: itemID, action: stagedAction)
                await onCommitted()
            } catch {
                self?.itemErrors[itemID] = error.localizedDescription
                self?.actionErrorMessage = error.localizedDescription
            }
        }
        expandedItemID = staged.expandedID
    }

    public func undoStaged(itemID: String) {
        staged.undo(itemID: itemID)
        expandedItemID = staged.expandedID
    }

    /// Focus view approvals answer at once (RN `PendingApprovalCard` respond, `InboxTabScreen.tsx:1143-1149`);
    /// only the grouped accordion stages with undo.
    public func respondApprovalNow(
        item: InboxDecisionItem,
        action: InboxDecisionAction,
        client: any GoatCoreClientProtocol
    ) async -> Bool {
        await perform(itemID: item.id) {
            try await client.resolveDecision(decisionID: item.id, action: action)
        }
    }

    public func flushStaged() async {
        await staged.flush()
    }

    public func submitDecision(
        item: InboxDecisionItem,
        using client: any GoatCoreClientProtocol
    ) async -> Bool {
        let optionID = decisionOptionIDs[item.id] ?? item.decision?.recommendedOptionID
        guard let optionID, !optionID.isEmpty else {
            itemErrors[item.id] = "Choose an option before submitting."
            return false
        }
        return await perform(itemID: item.id) {
            try await client.answerDecision(decisionID: item.id, answer: optionID)
        }
    }

    public func submitAnswers(
        item: InboxDecisionItem,
        routes: InboxRoutes
    ) async -> Bool {
        let answers = item.questions.map { question in
            let key = Self.draftKey(itemID: item.id, questionID: question.id)
            return InboxUserInputAnswer(
                questionID: question.id,
                selectedLabels: Array(questionSelections[key] ?? []).sorted(),
                customAnswer: customAnswers[key]
            )
        }
        let hasAnswer = answers.contains { answer in
            !answer.selectedLabels.isEmpty || !(answer.customAnswer ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
        guard hasAnswer else {
            itemErrors[item.id] = "Choose or type an answer before submitting."
            return false
        }
        guard let answerUserInput = routes.answerUserInput else { return false }
        let sent = await perform(itemID: item.id) {
            try await answerUserInput(item.id, answers)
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

    public func submitSecret(
        item: InboxDecisionItem,
        routes: InboxRoutes,
        declined: Bool
    ) async -> Bool {
        let submission = InboxSecretSubmission(
            value: secretValues[item.id],
            username: secretUsernames[item.id],
            password: secretPasswords[item.id],
            authenticatorKey: secretAuthenticators[item.id],
            card: secretCardFields[item.id] ?? [:],
            declined: declined
        )
        guard let answerSecretRequest = routes.answerSecretRequest else { return false }
        let sent = await perform(itemID: item.id) {
            try await answerSecretRequest(item.id, submission)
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

    public func respondHandoff(
        item: InboxDecisionItem,
        response: InboxHandoffResponse,
        routes: InboxRoutes
    ) async -> Bool {
        guard let respondHandoff = routes.respondHandoff else { return false }
        return await perform(itemID: item.id) {
            try await respondHandoff(item.id, response)
        }
    }

    private func perform(itemID: String, operation: () async throws -> Void) async -> Bool {
        guard !inFlightItemIDs.contains(itemID) else { return false }
        inFlightItemIDs.insert(itemID)
        itemErrors[itemID] = nil
        defer { inFlightItemIDs.remove(itemID) }
        do {
            try await operation()
            return true
        } catch {
            itemErrors[itemID] = error.localizedDescription
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    private func resolveHostState(
        for item: InboxDecisionItem,
        in snapshot: WorkspaceSnapshot?
    ) -> (resolved: String?, isAmbiguous: Bool) {
        if let machineID = item.machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !machineID.isEmpty {
            return (machineID, false)
        }
        let machines = snapshot?.machines ?? []
        let threads = snapshot?.threads ?? []

        func canonicalIDs(for raw: String) -> Set<String> {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return [] }
            let byID = machines.filter { $0.id == trimmed }.map(\.id)
            if !byID.isEmpty { return Set(byID) }
            let byName = machines.filter { $0.name == trimmed }.map(\.id)
            if !byName.isEmpty { return Set(byName) }
            return [trimmed]
        }

        let segments = item.sourceLabel
            .components(separatedBy: "·")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }

        var sourceMachineIDs = Set<String>()
        for segment in segments {
            let matched = machines
                .filter { $0.id == segment || $0.name == segment }
                .map(\.id)
            sourceMachineIDs.formUnion(matched)
        }

        var linkedMachineIDs = Set<String>()
        for thread in threads where thread.id == item.threadID && !thread.machineID.isEmpty {
            linkedMachineIDs.formUnion(canonicalIDs(for: thread.machineID))
        }

        if !linkedMachineIDs.isEmpty {
            if !sourceMachineIDs.isEmpty {
                let intersection = sourceMachineIDs.intersection(linkedMachineIDs)
                if intersection.count == 1, let exact = intersection.first {
                    return (exact, false)
                }
                return (nil, true)
            }
            if linkedMachineIDs.count == 1, let uniqueLinked = linkedMachineIDs.first {
                return (uniqueLinked, false)
            }
            return (nil, true)
        }

        if sourceMachineIDs.count == 1, let exactSource = sourceMachineIDs.first {
            return (exactSource, false)
        }
        if sourceMachineIDs.count > 1 {
            return (nil, true)
        }
        if machines.isEmpty {
            return (segments.last, false)
        }
        return (nil, false)
    }
}


import Foundation

/// Pull request actions that carry arguments of their own (PullRequestAction in forge_pr_write.rs).
public enum PullRequestForgeActionKind: String, CaseIterable, Sendable, Hashable {
    case rerunAllChecks = "rerun-all-checks"
    case enqueue = "enqueue-merge-queue"
    case dequeue = "dequeue-merge-queue"
    case dismissReview = "dismiss-review"
    case dispatchWorkflow = "dispatch-workflow"
}

/// The host refuses these without the head, review or workflow they are about (pr_writes_authorization.rs).
public enum PullRequestForgeAction: Sendable, Equatable {
    case rerunAllChecks(headSha: String)
    case enqueue(headSha: String)
    case dequeue(headSha: String)
    case dismissReview(reviewID: String, message: String)
    case dispatchWorkflow(headSha: String, workflowID: UInt64, inputs: [String: String])

    public var kind: PullRequestForgeActionKind {
        switch self {
        case .rerunAllChecks: .rerunAllChecks
        case .enqueue: .enqueue
        case .dequeue: .dequeue
        case .dismissReview: .dismissReview
        case .dispatchWorkflow: .dispatchWorkflow
        }
    }

    /// Only the keys the host accepts for the action. It refuses any other.
    var wireInput: [String: Any] {
        var input: [String: Any] = ["action": kind.rawValue]
        switch self {
        case .rerunAllChecks(let head), .enqueue(let head), .dequeue(let head):
            input["headSha"] = head
        case .dismissReview(let reviewID, let message):
            input["reviewId"] = reviewID
            input["message"] = message
        case .dispatchWorkflow(let head, let workflowID, let inputs):
            input["headSha"] = head
            input["workflowId"] = workflowID
            input["workflowInputs"] = inputs
        }
        return input
    }
}

/// When each action applies (WEB forge/V1PullRequestActions.tsx). The host checks all of it again.
enum PullRequestForgeActionRules {
    private static let holdLabels: Set<String> = ["hold", "on-hold", "do-not-merge", "dont-merge"]

    static func canPerform(_ kind: PullRequestForgeActionKind, on detail: PullRequestDetailRecord) -> Bool {
        guard detail.capabilities.forgeActions.contains(kind) else { return false }
        if kind == .dismissReview { return true }
        guard detail.entry.state == .open || detail.entry.state == .draft, !detail.entry.headSha.isEmpty else { return false }
        let queue = detail.mergeQueue
        switch kind {
        case .rerunAllChecks: return detail.checks.contains { isActionsCheck($0, in: detail.entry) }
        // Where auto-merge is allowed, enabling it is what puts a pull request into the queue.
        case .enqueue: return queue?.enabled == true && queue?.entryState == nil && queue?.autoMergeAllowed == false && !isHeld(detail)
        case .dequeue: return queue?.enabled == true && queue?.entryState != nil
        case .dispatchWorkflow, .dismissReview: return true
        }
    }

    /// Checks of other services. Re-run all leaves them alone.
    static func otherChecks(_ detail: PullRequestDetailRecord) -> Int {
        detail.checks.count { !isActionsCheck($0, in: detail.entry) }
    }

    private static func isActionsCheck(_ check: PrCheckRunItem, in entry: PullRequestListEntry) -> Bool {
        guard let url = check.detailsURL.flatMap(URL.init(string:)), let host = URL(string: entry.url)?.host,
              url.scheme == "https", url.user == nil, url.host?.lowercased() == host.lowercased() else { return false }
        let parts = url.path.split(separator: "/").map(String.init)
        return parts.count >= 5 && "\(parts[0])/\(parts[1])".lowercased() == entry.repository.lowercased()
            && parts[2] == "actions" && parts[3] == "runs" && UInt64(parts[4]) != nil
    }

    /// The author asked not to merge yet: a draft, a hold label, or a line that starts with HOLD
    /// (WEB forge/pullRequestHold.ts).
    static func isHeld(_ detail: PullRequestDetailRecord) -> Bool {
        if detail.entry.isDraft || detail.entry.state == .draft { return true }
        if detail.entry.labels.contains(where: { holdLabels.contains(labelKey($0.name)) }) { return true }
        let body = detail.body.replacingOccurrences(of: "(?s)<!--.*?-->", with: "", options: .regularExpression)
        var fence: String?
        for raw in body.components(separatedBy: .newlines) {
            let line = raw.trimmingCharacters(in: .whitespaces)
            let marker = String(line.prefix(3))
            if marker == "~~~" || marker == "\u{60}\u{60}\u{60}", fence == nil || fence == marker {
                fence = fence == nil ? marker : nil
            } else if fence == nil {
                let text = line.replacingOccurrences(
                    of: #"^(?:\s|[>#*_~|+\-\x60]|\d+[.)]\s|\[[ xX]\]\s)+"#, with: "", options: .regularExpression
                )
                if text.range(of: #"^HOLD\b"#, options: .regularExpression) != nil { return true }
            }
        }
        return false
    }

    private static func labelKey(_ name: String) -> String {
        name.lowercased().replacingOccurrences(of: "['\u{2019}]", with: "", options: .regularExpression)
            .replacingOccurrences(of: "[^a-z0-9]+", with: "-", options: .regularExpression)
            .trimmingCharacters(in: CharacterSet(charactersIn: "-"))
    }
}

/// The values of a workflow somebody starts by hand (WEB WorkflowDispatch.tsx).
struct PullRequestWorkflowForm: Equatable {
    /// The host takes one line of at most this length.
    private static let maxLength = 1_024

    let workflow: PullRequestDispatchWorkflowItem
    private(set) var values: [String: String]

    init(workflow: PullRequestDispatchWorkflowItem) {
        self.workflow = workflow
        values = workflow.inputs.reduce(into: [:]) { $0[$1.name] = $1.defaultValue }
    }

    mutating func set(_ name: String, _ value: String) {
        let line = String(String.UnicodeScalarView(value.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }))
        values[name] = String(line.prefix(Self.maxLength))
    }

    var isReady: Bool {
        workflow.inputs.allSatisfy { !$0.required || values[$0.name]?.isEmpty == false }
    }

    /// An empty field is left out, unless emptying it replaces a default.
    var payload: [String: String] {
        workflow.inputs.reduce(into: [:]) { result, field in
            guard let value = values[field.name], !value.isEmpty || field.defaultValue != nil else { return }
            result[field.name] = value
        }
    }
}

struct PullRequestForgeConfirmation: Identifiable, Equatable {
    let id = UUID()
    let title: String
    let message: String
    let confirmTitle: String
    let isDestructive: Bool
    let action: PullRequestForgeAction
}

extension PullRequestDetailViewModel {
    func canPerform(_ kind: PullRequestForgeActionKind) -> Bool {
        guard isConnected, let detail else { return false }
        return PullRequestForgeActionRules.canPerform(kind, on: detail)
    }

    func canDismiss(_ comment: PullRequestActivityComment) -> Bool {
        comment.kind == .reviewSummary && canPerform(.dismissReview)
            && ["APPROVED", "CHANGES_REQUESTED"].contains(comment.reviewState?.uppercased() ?? "")
    }

    /// Asks first. The action keeps the head the person saw, and the host refuses it once newer commits arrive.
    func requestForgeAction(_ kind: PullRequestForgeActionKind, locale: Locale = GoatL10n.activeLocale) {
        guard let detail, canPerform(kind) else { return }
        let head = detail.entry.headSha
        switch kind {
        case .rerunAllChecks:
            let others = PullRequestForgeActionRules.otherChecks(detail)
            var message = ForgeText.rerunAllBody.string(locale)
            if others > 0 { message += " " + ForgeText.rerunAllOthers.format(locale, String(others)) }
            pendingForgeConfirmation = PullRequestForgeConfirmation(
                title: ForgeText.rerunAll.string(locale), message: message, confirmTitle: ForgeText.rerun.string(locale),
                isDestructive: false, action: .rerunAllChecks(headSha: head)
            )
        case .enqueue:
            pendingForgeConfirmation = PullRequestForgeConfirmation(
                title: ForgeText.enqueue.string(locale), message: ForgeText.enqueueBody.format(locale, detail.entry.baseBranch),
                confirmTitle: ForgeText.enqueueConfirm.string(locale), isDestructive: false, action: .enqueue(headSha: head)
            )
        case .dequeue:
            pendingForgeConfirmation = PullRequestForgeConfirmation(
                title: ForgeText.dequeue.string(locale), message: ForgeText.dequeueBody.string(locale),
                confirmTitle: ForgeText.dequeueConfirm.string(locale), isDestructive: true, action: .dequeue(headSha: head)
            )
        case .dismissReview, .dispatchWorkflow:
            return
        }
    }

    func confirmForgeAction(locale: Locale = GoatL10n.activeLocale) async {
        guard let pending = pendingForgeConfirmation else { return }
        pendingForgeConfirmation = nil
        await runForgeAction(pending.action, locale: locale)
    }

    @discardableResult
    func dismissReview(id: String, reason: String, locale: Locale = GoatL10n.activeLocale) async -> Bool {
        let message = String(reason.trimmingCharacters(in: .whitespacesAndNewlines).prefix(1_024))
        guard !message.isEmpty else { return false }
        return await runForgeAction(.dismissReview(reviewID: id, message: message), locale: locale)
    }

    @discardableResult
    func rerunFailedChecks(locale: Locale = GoatL10n.activeLocale) async -> Bool {
        guard !isPerformingAction, let detail, !detail.entry.headSha.isEmpty else { return false }
        isPerformingAction = true
        defer { isPerformingAction = false }
        do {
            try await coordinator.client.rerunFailedPullRequestChecks(target: target, headSha: detail.entry.headSha)
            coordinator.bumpRefresh(for: target)
            showFeedback(ForgeText.rerunAllDone.string(locale), isError: false)
            return true
        } catch {
            showFeedback(PullRequestErrorText.message(error, locale: locale), isError: true)
            return false
        }
    }

    @discardableResult
    func runForgeAction(_ action: PullRequestForgeAction, locale: Locale = GoatL10n.activeLocale) async -> Bool {
        guard !isPerformingAction else { return false }
        isPerformingAction = true
        defer { isPerformingAction = false }
        do {
            try await coordinator.client.runPullRequestForgeAction(target: target, action: action)
            coordinator.bumpRefresh(for: target)
            let done: ForgeText = switch action.kind {
            case .rerunAllChecks: .rerunAllDone
            case .enqueue: .enqueueDone
            case .dequeue: .dequeueDone
            case .dismissReview: .dismissDone
            case .dispatchWorkflow: .dispatchDone
            }
            showFeedback(done.string(locale), isError: false)
            return true
        } catch {
            showFeedback(PullRequestErrorText.message(error, locale: locale), isError: true)
            return false
        }
    }
}

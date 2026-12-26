import Foundation
import Observation

/// Whether the host holds this thread's queue (web `useQueueCasControl`, `useQueueControl.ts:26-116`).
@Observable
@MainActor
public final class ThreadQueueHoldState {
    public internal(set) var isHeld = false
    public internal(set) var isBusy = false
    /// The queue changed on another device while this one tried to hold or resume it.
    public internal(set) var showsConflict = false
    /// The newest revision a hold or list answer named. A page read before that answer can still carry an older one.
    @ObservationIgnored var answeredRevision: UInt64 = 0
    /// Later requests win, so a slow list answer never undoes a hold.
    @ObservationIgnored var request: UInt64 = 0

    public init() {}
}

@MainActor
extension ThreadDetailViewModel {
    private static let holdStates = ThreadDetailSideStates { ThreadQueueHoldState() }

    public var queueHoldState: ThreadQueueHoldState { Self.holdStates.state(for: self) }

    /// Hold is for messages queued on the host. Messages waiting on the phone are not in that queue.
    public var canHoldQueue: Bool {
        client is any GoatThreadQueueBackfillClientProtocol && !hostQueuedInputs.isEmpty && !isMachineOffline
    }

    /// The revision to send with a queue change.
    var currentQueueRevision: UInt64? {
        let answered = queueHoldState.answeredRevision
        guard let queueRevision else { return answered > 0 ? answered : nil }
        return max(queueRevision, answered)
    }

    public func refreshQueueHold() async {
        let state = queueHoldState
        guard canHoldQueue, !state.isBusy, let queue = client as? any GoatThreadQueueBackfillClientProtocol else { return }
        state.request &+= 1
        let request = state.request
        do {
            let snapshot = try await queue.listThreadQueuedInputs(threadID: inlineDiffScopedThreadID)
            guard request == state.request else { return }
            state.isHeld = snapshot.held
            if snapshot.queueRevision > state.answeredRevision { state.showsConflict = false }
            adoptQueueRevision(snapshot.queueRevision)
        } catch {
            GoatCoreLog.info("Queue hold state not read for \(threadID): \(error.localizedDescription)")
        }
    }

    @discardableResult
    public func setQueueHeld(_ held: Bool) async -> Bool {
        let state = queueHoldState
        guard canHoldQueue, !state.isBusy, !isQueueMutating,
              let queue = client as? any GoatThreadQueueBackfillClientProtocol else { return false }
        state.request &+= 1
        state.isBusy = true
        state.showsConflict = false
        defer { state.isBusy = false }
        let scopedID = inlineDiffScopedThreadID
        let expected = currentQueueRevision
        do {
            let snapshot = try await queue.holdThreadQueue(threadID: scopedID, held: held, expectedQueueRevision: expected)
            state.isHeld = snapshot.held
            adoptQueueRevision(snapshot.queueRevision)
        } catch {
            // The host refuses a change made against an older queue. The list says what the queue is now.
            if let current = try? await queue.listThreadQueuedInputs(threadID: scopedID), current.queueRevision != expected ?? 0 {
                state.isHeld = current.held
                state.showsConflict = true
                silentRefreshGeneration &+= 1
                adoptQueueRevision(current.queueRevision)
                adoptQueuedInputs(current.queuedInputs)
            } else {
                sessionActionAlert = ComposerAlert(
                    title: ThreadQueueHoldL10n.failed(held: held, locale: GoatL10n.activeLocale),
                    message: GoatCoreError.userFacingMessage(for: error, fallback: error.localizedDescription)
                )
            }
            return false
        }
        // Resuming can start the next message at once.
        if !held { await refreshSilently() }
        return true
    }

    /// A queue answer has the texts and their order, without who wrote a message or which model answers it. Rows already
    /// known keep that. A new row offers no Steer until the thread's own list says more.
    func adoptQueuedInputs(_ answered: [ThreadQueuedInputSummary]) {
        let known = Dictionary(hostQueuedInputs.map { ($0.inputID, $0) }, uniquingKeysWith: { first, _ in first })
        hostQueuedInputs = answered.map { input in
            known[input.inputID]?.replacing(text: input.text, mode: input.mode)
                ?? ThreadQueuedInputSummary(
                    inputID: input.inputID, text: input.text, mode: input.mode, isFromPerson: input.isFromPerson,
                    hasModelOverride: true, attachments: input.attachments, quote: input.quote
                )
        }
    }

    private func adoptQueueRevision(_ revision: UInt64) {
        guard revision > 0 else { return }
        let state = queueHoldState
        state.answeredRevision = max(state.answeredRevision, revision)
        if revision > queueRevision ?? 0 { queueRevision = revision }
    }
}

/// Copy from the web queue strip (`composer.queued.*`).
public enum ThreadQueueHoldL10n {
    private static func pick(_ en: GoatL10nSourceText, _ ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func holdButton(held: Bool, locale: Locale) -> String {
        held ? pick("Resume", "재개", locale) : pick("Hold", "보류", locale)
    }

    public static func holdAccessibility(held: Bool, locale: Locale) -> String {
        held ? pick("Resume queued messages", "대기 중인 메시지 재개", locale) : pick("Hold queued messages", "대기 중인 메시지 보류", locale)
    }

    public static func heldBadge(locale: Locale) -> String { pick("Held", "보류됨", locale) }

    public static func conflict(locale: Locale) -> String {
        pick("Queue changed elsewhere; refreshed to the latest order.", "다른 곳에서 대기열이 변경되어 최신 순서로 새로고침했습니다.", locale)
    }

    public static func queuedCount(_ count: Int, locale: Locale) -> String {
        count == 1
            ? pick("1 queued message", "대기 중인 메시지 1개", locale)
            : pick("\(count) queued messages", "대기 중인 메시지 \(count)개", locale)
    }

    static func failedToSend(_ locale: Locale) -> String { GoatL10n.sourceText("Failed to send", locale: locale) }
    static func queuedMessage(_ locale: Locale) -> String { GoatL10n.sourceText("Queued message", locale: locale) }
    static func queuedAttachment(_ locale: Locale) -> String { GoatL10n.sourceText("Queued attachment", locale: locale) }
    static func retry(_ locale: Locale) -> String { GoatL10n.sourceText("Retry queued message", locale: locale) }
    static func moveUp(_ locale: Locale) -> String { GoatL10n.sourceText("Move queued message up", locale: locale) }
    static func moveDown(_ locale: Locale) -> String { GoatL10n.sourceText("Move queued message down", locale: locale) }
    static func edit(_ locale: Locale) -> String { GoatL10n.sourceText("Edit queued message", locale: locale) }
    static func remove(_ locale: Locale) -> String { GoatL10n.sourceText("Remove queued message", locale: locale) }

    static func failed(held: Bool, locale: Locale) -> String {
        held ? pick("Could not hold the queue", "대기열을 보류하지 못했어요", locale)
            : pick("Could not resume the queue", "대기열을 재개하지 못했어요", locale)
    }
}

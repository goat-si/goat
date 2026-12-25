import Foundation
import Observation

/// What a thread screen knows about opening its thread, next to the messages themselves (`ThreadDetailViewModel.loadState`).
@Observable
@MainActor
public final class ThreadOpenStatus {
    /// The connection as the screen names it, after its delays.
    public internal(set) var link: ThreadLinkState = .quiet
    /// When the machine last sent the messages on screen.
    public internal(set) var savedAt: Date?
    /// The messages on screen came from the machine in this session.
    public internal(set) var isFromHost = false
    /// False while approvals and questions on screen come from a saved page and may have been settled since.
    public internal(set) var requestsConfirmed = true
    public internal(set) var failure: ThreadOpenFailure?
    /// A load failed before: the next one shows its skeleton at once, never a blank canvas after a failure.
    public internal(set) var hasFailed = false
    public internal(set) var isRequesting = false
    /// The last socket to the thread's machine. It stays while the machine is away, so a new value means a new connection.
    public internal(set) var liveSocketID: String?

    /// Observed: views draw before it is resolved and choose their connection row by it.
    var client: (any ThreadOpenClient)?
    @ObservationIgnored var isClientResolved = false
    /// Reads the thread list, so a title that arrives there later shows too.
    @ObservationIgnored var titleSeed: (@MainActor () -> ThreadTitleSeed?)?
    @ObservationIgnored var now: @MainActor () -> Date = { Date() }

    @ObservationIgnored private var timeline = ThreadLinkTimeline()
    @ObservationIgnored private var wake: Task<Void, Never>?

    /// The load that holds live refreshes back until its first page settled and the replay after it ended.
    @ObservationIgnored private var hold: UUID?
    @ObservationIgnored var heldRefresh = false
    @ObservationIgnored var isFirstPagePending = false
    @ObservationIgnored var settling: Task<Void, Never>?
    /// Reads the window behind the first page; true once older messages arrived.
    @ObservationIgnored var filling: Task<Bool, Never>?
    @ObservationIgnored var failedSocketID: String?
    /// Why the last send waits, shown until the machine confirms the open requests.
    @ObservationIgnored var heldSendMessage: String?
    /// Frames of this thread arrived after its load failed, so the connection works again.
    @ObservationIgnored var heardSinceFailure = false
    /// The socket the newest page was last asked for on.
    @ObservationIgnored var askedSocketID: String?
    /// Runs when something begins to wait longer than a working connection needs, also when the screen says nothing about it.
    @ObservationIgnored var onLongWait: (@MainActor () -> Void)?
    /// Whether the connection to the thread's machine may be called slow.
    @ObservationIgnored var isLinkSlow: (@MainActor () -> Bool)?
    @ObservationIgnored private var waitsLong = false
    @ObservationIgnored let reads = ThreadOpenReads()
    @ObservationIgnored let slowRetry = ThreadSlowRetry()

    public init() {}

    // MARK: Connection

    func beginRequest(announcesSync: Bool) -> UUID {
        let id = UUID()
        update { $0.requests[id] = .init(startedAt: now(), announcesSync: announcesSync) }
        return id
    }

    func endRequest(_ id: UUID) { update { $0.requests[id] = nil } }

    func noteSocket(_ status: ThreadSocketStatus) {
        if case .up(let id) = status, liveSocketID != id { liveSocketID = id }
        update {
            switch status {
            case .up: $0.socketDownSince = nil
            case .down: $0.socketDownSince = $0.socketDownSince ?? now()
            case .signInRequired: $0.failure = .signInRequired
            }
        }
    }

    func setReconnecting(_ isReconnecting: Bool) { update { $0.isReconnecting = isReconnecting } }

    func noteFailure(_ failure: ThreadOpenFailure, socket: ThreadSocketStatus?) {
        self.failure = failure
        heardSinceFailure = false
        // The socket the page was asked for on. Another one that is up by now has not failed yet.
        failedSocketID = if case .up = socket { askedSocketID } else { nil }
        update { $0.failure = failure.kind }
        if let socket { noteSocket(socket) }
    }

    /// Notes where the messages now on screen came from.
    func notePage(savedAt: Date?, isFromHost: Bool, confirmsRequests: Bool) {
        if self.savedAt != savedAt { self.savedAt = savedAt }
        if self.isFromHost != isFromHost { self.isFromHost = isFromHost }
        if requestsConfirmed != confirmsRequests { requestsConfirmed = confirmsRequests }
        guard isFromHost else { return }
        if failure != nil { failure = nil }
        hasFailed = false
        slowRetry.reset()
        update { $0.failure = nil; $0.socketDownSince = nil }
    }

    private func update(_ change: (inout ThreadLinkTimeline) -> Void) {
        change(&timeline)
        let requesting = !timeline.requests.isEmpty
        if isRequesting != requesting { isRequesting = requesting }
        advance()
    }

    private func advance() {
        wake?.cancel()
        wake = nil
        let isLinkSlow = !timeline.requests.isEmpty && isLinkSlow?() == true
        if timeline.isLinkSlow != isLinkSlow { timeline.isLinkSlow = isLinkSlow }
        let next = timeline.advance(to: now())
        if link != timeline.shown { link = timeline.shown }
        let waits = timeline.waitsLong(at: now())
        if waits != waitsLong {
            waitsLong = waits
            if waits { onLongWait?() }
        }
        guard let next else { return }
        let delay = max(0, next.timeIntervalSince(now())) + 0.01
        wake = Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            if !Task.isCancelled { self?.advance() }
        }
    }

    // MARK: Holding live refreshes

    var isHolding: Bool { hold != nil }

    func beginHold() -> UUID {
        let id = UUID()
        hold = id
        heldRefresh = false
        isFirstPagePending = true
        settling?.cancel()
        settling = nil
        return id
    }

    /// Ends the hold and returns whether a refresh waited; nil when a newer load took over.
    func endHold(_ id: UUID) -> Bool? {
        guard hold == id else { return nil }
        hold = nil
        isFirstPagePending = false
        defer { heldRefresh = false }
        return heldRefresh
    }
}

extension ThreadDetailViewModel {
    // MARK: - State

    public var contentState: ThreadContentState {
        switch loadState {
        case .idle, .loading: return .skeleton
        case .failed(let message): return .coldFailure(opening.failure ?? ThreadOpenFailure(kind: .hostError, details: message))
        case .loaded(let detail):
            if opening.client == nil {
                guard detail.isMachineOffline || detail.connection.phase == .offline else { return .live }
                return ThreadOpenFacts.hasContent(detail) ? .cached : .coldFailure(ThreadOpenFailure(kind: .offline, details: ""))
            }
            if opening.isFromHost { return .live }
            if ThreadOpenFacts.hasContent(detail) || !outboxEntries.isEmpty { return .cached }
            return opening.failure.map(ThreadContentState.coldFailure) ?? .skeleton
        }
    }

    public var linkState: ThreadLinkState {
        guard opening.client == nil else { return opening.link }
        // Preview names its own connection.
        return switch connection.phase {
        case .offline: .offline
        case .connecting, .reconnecting: .reconnecting
        case .connected, .refused: opening.link
        }
    }

    public var savedAt: Date? { opening.savedAt ?? connection.snapshotCapturedAt }

    public var titleSeed: ThreadTitleSeed? { opening.titleSeed?() }

    var openMachineName: String? {
        let loaded: String? = if case .loaded(let detail) = loadState { detail.summary.machineName } else { nil }
        return [loaded, titleSeed?.machineName, connection.machineLabel, machineID.flatMap(GoatMachineNameDirectory.shared.name(for:))]
            .compactMap { $0 }.first { !$0.isEmpty }
    }

    func openPresentation(locale: Locale, now: Date = Date()) -> ThreadOpenPresentation {
        ThreadOpenPresentation(content: contentState, link: linkState, machine: openMachineName, savedAt: savedAt, now: now, locale: locale)
    }

    /// The screen shows saved messages that no page from the machine confirmed yet.
    var needsFirstPage: Bool { opening.client != nil && !opening.isFromHost && !opening.isHolding }
    /// Messages from the machine are on screen, so a screen that shows this thread again refreshes them itself.
    var holdsNewestPage: Bool { isDetailLoaded && !needsFirstPage }

    /// Saved messages are on screen while the machine is asked for the newest ones.
    var awaitsFirstPage: Bool { opening.client != nil && !opening.isFromHost && opening.isRequesting }

    /// A signed-out machine takes no message. A deleted thread has no loaded messages, so it cannot send either.
    var opensForSending: Bool { opening.failure?.kind != .signInRequired }

    // MARK: - Pages

    func resolveOpenClient() async throws {
        guard !opening.isClientResolved else { return }
        opening.client = try await ThreadOpenClientResolver.resolve(client)
        opening.isClientResolved = true
        opening.onLongWait = { [weak self] in
            guard let self else { return }
            self.opening.client?.probeIfSlow(threadID: self.threadID, machineID: self.machineID)
        }
        opening.isLinkSlow = { [weak self] in
            guard let self else { return false }
            return self.opening.client?.showsSlowNotice(threadID: self.threadID, machineID: self.machineID) ?? false
        }
    }

    /// `readsAgain` is false for a caller that reads the thread itself next.
    func syncSocketStatus(readsAgain: Bool = true) {
        guard let opener = opening.client else { return }
        let wasOffline = opening.link == .offline, wasBehind = opening.isBehind
        let status = opener.threadSocketStatus(threadID: threadID, machineID: machineID)
        opening.noteSocket(status)
        clearOlderHistoryErrorOnNewSocket()
        // A connection that came back brings the messages up to date, also when nothing else announces the thread.
        guard readsAgain, case .up(let socketID) = status else { return }
        if socketID != opening.askedSocketID, wasBehind || opening.reads.isWaiting(besides: socketID) {
            readAgain(on: socketID)
        } else if wasOffline, isDetailLoaded {
            // A machine behind a hub can stay away while the hub's socket is up. Then every change asks, so those wait their turn.
            requestLiveRefresh(debounceMs: 150, urgent: opening.failure?.kind != .unreachable)
        }
    }

    var heldMessages: ThreadOpenHeld { !isDetailLoaded ? .nothing : opening.isFromHost ? .machinePage : .savedPage }

    func readOpenPage(over held: ThreadOpenHeld) async throws -> ThreadOpenPage {
        try await resolveOpenClient()
        if let opener = opening.client {
            holdHistory()
            defer { holdHistory() }
            while true {
                var socketID: String?
                if case .up(let id) = opener.threadSocketStatus(threadID: threadID, machineID: machineID) { socketID = id }
                if let socketID { opening.askedSocketID = socketID }
                let shownFrom = historyToKeep
                do {
                    return try await opening.reads.run(on: socketID) { [threadID, machineID] in
                        try await opener.readThread(threadID: threadID, machineID: machineID, over: held, shownFrom: shownFrom)
                    }
                } catch is ThreadOpenReads.Superseded {
                    GoatCoreLog.info("The thread's socket was replaced while its page was on its way; asking again")
                }
            }
        }
        let detail = try await client.loadThreadDetail(threadID: threadID, machineID: machineID)
        return ThreadOpenPage(
            detail: detail, savedAt: detail.connection.snapshotCapturedAt, isFromHost: !detail.isMachineOffline, lineCount: detail.messages.count
        )
    }

    func show(_ page: ThreadOpenPage, requestedAt: UInt64) {
        if !page.isFromHost, case .loaded(let current) = loadState, ThreadOpenFacts.hasContent(current),
           !ThreadOpenFacts.hasContent(page.detail) || startsLater(page.detail, than: current) {
            // The device no longer holds this thread, or less of it, but the screen does: the messages stay.
            syncSocketStatus()
            return
        }
        applyLoadedDetail(page.detail, requestedAt: requestedAt)
        opening.notePage(
            savedAt: page.isFromHost ? page.savedAt ?? opening.now() : page.savedAt, isFromHost: page.isFromHost,
            confirmsRequests: page.isFromHost || opening.client == nil
        )
        if opening.requestsConfirmed, let held = opening.heldSendMessage {
            if sendErrorMessage == held { sendErrorMessage = nil }
            opening.heldSendMessage = nil
        }
        syncSocketStatus()
    }

    /// Keeps what is on screen and names the failure next to it. Without messages, and for a thread its machine deleted, the
    /// failure takes the screen.
    func noteOpenFailure(_ error: any Error) {
        let failure = ThreadOpenFailure(error)
        let socket = opening.client?.threadSocketStatus(threadID: threadID, machineID: machineID)
        opening.noteFailure(failure, socket: socket)
        if isDetailLoaded, opening.client == nil || failure.kind != .deleted {
            GoatCoreLog.info("Thread refresh failed; the loaded thread stays: \(failure.details)")
        } else {
            opening.hasFailed = true
            loadState = .failed(failure.details)
        }
        if case .up(let id) = socket, id != opening.askedSocketID {
            // The request went down with its socket, and the next one is up already.
            readAgain(on: id)
        } else if failure.kind == .slow {
            retryAfterSlowAnswer()
        } else {
            opening.slowRetry.reset()
        }
    }

    /// A message cannot settle an approval that the machine has not confirmed. Says so instead of keeping the draft in silence.
    func explainHeldSend() {
        guard !opening.requestsConfirmed else { return }
        let copy = ThreadOpenCopy(machine: openMachineName, locale: GoatL10n.activeLocale)
        let message = opening.isRequesting ? copy.checkingRequest : linkState == .offline ? copy.isOffline : copy.couldNotUpdate
        opening.heldSendMessage = message
        sendErrorMessage = message
    }

    /// A failed load is tried again on its own only when something changed: another socket, or frames of this thread. A page that
    /// did not come in time is also tried again after a wait (`ThreadSlowRetry`).
    var retriesFailedLoad: Bool {
        guard let opener = opening.client, let failure = opening.failure else { return true }
        guard case .up(let socketID) = opener.threadSocketStatus(threadID: threadID, machineID: machineID) else { return false }
        return failure.kind == .offline || socketID != opening.failedSocketID
            || (failure.kind == .slow && (opening.heardSinceFailure || opening.slowRetry.isTrying))
    }

    // MARK: - After the first page

    /// Fills the window behind the first page and waits for the replay, then runs at most one refresh for everything that
    /// arrived meanwhile.
    func settleOpening(_ hold: UUID, page: ThreadOpenPage) {
        opening.isFirstPagePending = false
        guard let opener = opening.client, page.isFromHost else {
            guard let waited = opening.endHold(hold), let opener = opening.client else { return }
            // A connection that came up while the saved messages were read is used now.
            var isUp = false
            if case .up = opener.threadSocketStatus(threadID: threadID, machineID: machineID) { isUp = true }
            if waited || isUp { requestLiveRefresh(debounceMs: 150) }
            return
        }
        let missing = ThreadHistoryPageMerger.defaultPageLimit - page.lineCount
        let filling = missing > 0 && page.detail.hasMoreHistory
            ? Task { [weak self] in await self?.fillWindow(opener, limit: missing) ?? false } : nil
        opening.filling = filling
        opening.settling = Task { [weak self, threadID, machineID] in
            _ = await filling?.value
            await opener.waitForThreadReplay(threadID: threadID, machineID: machineID)
            guard !Task.isCancelled, let self, self.opening.endHold(hold) == true else { return }
            self.requestLiveRefresh(debounceMs: 100)
        }
    }

    /// Older lines nobody asked for yet: a failure is only logged, and scrolling up asks again.
    private func fillWindow(_ opener: any ThreadOpenClient, limit: Int) async -> Bool {
        defer { opening.filling = nil }
        let explicitGen = explicitLoadGeneration, requested = beginSnapshotRequest()
        do {
            guard let page = try await opener.fillThread(threadID: threadID, machineID: machineID, limit: limit),
                  explicitGen == explicitLoadGeneration, isDetailLoaded else { return false }
            silentRefreshGeneration &+= 1
            applyLoadedDetail(page.detail, requestedAt: requested)
            return true
        } catch {
            GoatCoreLog.info("Older messages were not filled in: \(error.localizedDescription)")
            return false
        }
    }

    /// What a failed scroll up says. The raw error stays in the log.
    func olderHistoryMessage(_ error: any Error) -> String {
        guard opening.client != nil else { return error.localizedDescription }
        let failure = ThreadOpenFailure(error)
        GoatCoreLog.info("Older messages failed to load: \(failure.details)")
        let copy = ThreadOpenCopy(machine: openMachineName, locale: GoatL10n.activeLocale)
        return failure.kind == .offline || failure.kind == .unreachable ? copy.isOffline : copy.failureMessage(failure.kind)
    }
}

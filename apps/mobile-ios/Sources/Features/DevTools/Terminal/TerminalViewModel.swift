import Foundation
import Observation
#if canImport(UIKit)
import UIKit
#endif

@Observable
@MainActor
public final class TerminalViewModel {
    private enum SessionOperationKind {
        case input(payload: String)
        case clearScrollback
        case reconnect
        case restart
    }

    private struct QueuedSessionOperation {
        let kind: SessionOperationKind
        let continuation: CheckedContinuation<Void, Never>
    }

    public let threadID: String?
    public let environmentID: String?
    public let routeTarget: GoatTerminalTarget?
    public private(set) var access = TerminalAccess(canRead: false, canOperate: false, isMac: false)
    public var browseMode = false
    public var pendingModifier = TerminalPendingModifier()
    public var closeFailed = false
    public private(set) var isClosing = false
    /// The one terminal text size, shared with Settings > Appearance.
    public var textSize: Double { preferences.document.resolvedTerminalFontSize }
    @ObservationIgnored private let preferences: SettingsPreferences
    public let client: any GoatCoreClientProtocol
    @ObservationIgnored var flushComposition: (() -> String)?
    @ObservationIgnored let terminalStore = RustTerminalStoreBridge()
    @ObservationIgnored private var stagedLaunch: (terminalID: String, launch: PendingTerminalLaunch)?
    @ObservationIgnored private var didCommitStagedLaunch = false

    public private(set) var loadState: TerminalLoadState = .idle
    public private(set) var isSendingInput: Bool = false
    public private(set) var isReconnecting: Bool = false
    /// The person asked for a new process. Typing waits for it, since input meant for the old one must not run in the new one.
    public private(set) var isRestarting: Bool = false
    public internal(set) var isOpeningTui: Bool = false
    /// True when the terminal is awaiting cursor-based transport resubscribe or `herdr-core` `signaled`
    /// self-recovery (never invokes destructive `terminal_restart`).
    public private(set) var isTransportReconnecting: Bool = false
    private var bannerMessageValue: String?
    public private(set) var bannerMessage: String? {
        get {
            guard let bannerMessageValue else { return nil }
            if bannerMessageValue == "Clipboard paste is unavailable." {
                return GoatL10n.sourceText("Clipboard paste is unavailable.")
            }
            return bannerMessageValue
        }
        set { bannerMessageValue = newValue }
    }
    public private(set) var threadProjectTitle: String?
    public private(set) var threadBranch: String?
    public private(set) var threadWorktreePath: String?
    /// The cells that fit on this phone, as the surface last measured them (TerminalViewModel+AutoFit.swift).
    var localGrid: TerminalDimensions?
    /// The terminal `localGrid` was measured for.
    @ObservationIgnored var measuredSessionID: String?
    var pendingFit: TerminalPendingFit?
    @ObservationIgnored var fitTask: Task<Void, Never>?
    public func showOutputError(_ message: String) { bannerMessage = message }

    private var loadGeneration: UInt64 = 0
    private var pendingOperationsBySession: [String: [QueuedSessionOperation]] = [:]
    private var reconnectingInputs: [String: [String]] = [:]
    private var reconnectingSessionID: String?
    private var drainingSessionIDs: Set<String> = []
    private var activeInputOperations: Int = 0

    internal var pendingInputCount: Int {
        reconnectingInputs.values.reduce(0) { $0 + $1.count } + pendingOperationsBySession.values.reduce(0) { partial, ops in
            partial + ops.reduce(0) { count, op in
                if case .input = op.kind { return count + 1 }
                return count
            }
        }
    }

    var queuedReconnectInputCount: Int {
        guard let id = activeSession?.sessionID else { return 0 }
        return reconnectingInputs[id]?.count ?? 0
    }

    public init(threadID: String? = nil, client: any GoatCoreClientProtocol,
                environmentID: String? = nil, target: GoatTerminalTarget? = nil,
                preferences: SettingsPreferences = .app) {
        self.threadID = threadID
        self.client = client
        self.environmentID = environmentID
        self.routeTarget = target
        self.preferences = preferences
    }

    public var snapshot: TerminalSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public var sessions: [TerminalSessionItem] {
        snapshot?.sessions ?? []
    }

    public var activeSession: TerminalSessionItem? {
        guard let snap = snapshot else { return nil }
        if let activeID = snap.activeSessionID,
           let found = snap.sessions.first(where: { $0.sessionID == activeID }) {
            return found
        }
        return snap.sessions.first
    }

    /// Set when the screen should leave: its terminal closed or exited and no other terminal of the thread is live.
    public private(set) var exitRequested = false

    /// RN `useTerminalExitNavigation`: a shell that exited moves the screen to the previous live terminal of the
    /// thread, else the screen leaves (`ThreadTerminalRouteScreen.tsx:255-263,276`).
    public func activeSessionExited() async {
        guard let id = activeSession?.sessionID else { exitRequested = true; return }
        await leave(exited: id)
    }

    /// Scoped exit navigation for a specific session ID so duplicate exit callbacks never kick the user
    /// out of a surviving live terminal that was already switched to.
    private func sessionExited(id: String) async {
        guard activeSession?.sessionID == id,
              activeSession?.status == .exited,
              reconnectingSessionID != id else {
            return
        }
        await leave(exited: id)
    }

    /// A screen with no terminal to show leaves (RN never shows an empty terminal screen).
    public func requestExit() { exitRequested = true }

    private func leave(exited id: String) async {
        if let next = previousLiveTerminalId(sessions: siblings(of: id), exited: id) {
            await openSession(next)
        } else {
            exitRequested = true
        }
    }

    /// P0-12: Preserve explicit `environmentID` when calling `threadID`-only client APIs so non-active
    /// paired machines never fall back to `activeMachineID`.
    private var clientThreadID: String? {
        guard let threadID, !threadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return nil
        }
        if HostScopedThreadID.parse(threadID) != nil {
            return threadID
        }
        if let environmentID, !environmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return HostScopedThreadID.format(environmentID: environmentID, threadID: threadID)
        }
        return threadID
    }

    private func refreshThreadHeaderContext() async {
        guard let live = await LiveGoatCoreClient.resolveLiveClient(from: client),
              let ctx = live.terminalHeaderContext(environmentID: environmentID, threadID: clientThreadID ?? threadID) else {
            return
        }
        threadProjectTitle = ctx.projectTitle
        threadBranch = ctx.branch
        threadWorktreePath = ctx.worktreePath
    }

    public func load() async {
        loadGeneration &+= 1
        let gen = loadGeneration
        loadState = .loading
        bannerMessage = nil
        stagedLaunch = nil
        didCommitStagedLaunch = false
        await refreshThreadHeaderContext()
        do {
            let next = try await client.loadTerminalSnapshot(threadID: clientThreadID)
            guard gen == loadGeneration else { return }
            let clamped = Self.clampedSnapshot(next)
            terminalStore.syncSnapshot(clamped)
            loadState = .loaded(clamped)
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    /// RN ThreadTerminalRouteScreen.tsx:117-140 resolves a no-ID route from the first list.
    public func loadRoute() async {
        await refreshThreadHeaderContext()
        guard let environmentID, let target = routeTarget else {
            await load()
            guard let id = activeSession?.environmentID else { return }
            do { access = try await client.terminalAccess(environmentID: id) }
            catch { loadState = .failed(error.localizedDescription) }
            return
        }
        loadState = .loading
        do {
            access = try await client.terminalAccess(environmentID: environmentID)
            guard access.canRead || access.canOperate else { loadState = .failed(TerminalL10n.string(.accessUnavailable)); return }
            let listed = access.canRead ? try await client.loadTerminalSnapshot(threadID: clientThreadID)
                : TerminalSnapshot(revision: 0, activeSessionID: nil, sessions: [])
            let result: TerminalSnapshot
            if case .projectScript(let id) = target {
                guard access.canOperate else { loadState = .failed(TerminalL10n.string(.operationUnavailable)); return }
                result = try await client.runTerminalProjectScript(threadID: clientThreadID, scriptID: id)
            } else if let id = terminalRouteID(target: target, sessions: listed.sessions, canOperate: access.canOperate) {
                if access.canOperate {
                    let rawThreadForLaunch = threadID.map(HostScopedThreadID.rawThreadID(from:)) ?? ""
                    if stagedLaunch?.terminalID != id,
                       let taken = PendingTerminalLaunchStore.shared.take(
                           environmentId: environmentID,
                           threadId: rawThreadForLaunch,
                           terminalId: id
                       ) {
                        stagedLaunch = (terminalID: id, launch: taken)
                        didCommitStagedLaunch = false
                    }
                    if let staged = stagedLaunch, staged.terminalID == id {
                        if let stagedWt = staged.launch.worktreePath,
                           !stagedWt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                           let live = await LiveGoatCoreClient.resolveLiveClient(from: client) {
                            result = try await live.openTerminal(
                                environmentID: environmentID,
                                threadID: threadID,
                                terminalID: id,
                                cwd: staged.launch.cwd,
                                worktreePath: stagedWt,
                                initialInput: staged.launch.initialInput
                            )
                        } else {
                            result = try await client.openTerminal(
                                environmentID: environmentID,
                                threadID: threadID,
                                terminalID: id,
                                cwd: staged.launch.cwd,
                                initialInput: staged.launch.initialInput
                            )
                        }
                        // P2-7: Host-assigned terminal ID (e.g. `t7`) replaces the client-generated launch ID (`term-1-uuid`),
                        // so rebind `stagedLaunch` to the returned active session when non-nil so `onOpened` commits cleanly.
                        if let assignedID = result.activeSessionID, !assignedID.isEmpty {
                            stagedLaunch = (terminalID: assignedID, launch: staged.launch)
                        }
                    } else {
                        result = try await client.openTerminal(threadID: clientThreadID, terminalID: id)
                    }
                } else if listed.sessions.contains(where: { $0.sessionID == id }) {
                    result = TerminalSnapshot(revision: listed.revision, activeSessionID: id,
                                              resizeDebounceMs: listed.resizeDebounceMs, sessions: listed.sessions)
                } else {
                    loadState = .failed(TerminalL10n.string(.accessUnavailable))
                    return
                }
            } else { loadState = .failed(TerminalL10n.string(.unavailable)); return }
            let clamped = Self.clampedSnapshot(result)
            terminalStore.syncSnapshot(clamped)
            loadState = .loaded(clamped)
            commitStagedLaunchIfRunning(in: result.sessions)
        } catch { loadState = .failed(error.localizedDescription) }
    }

    /// RN TerminalHeader.tsx:91-109,125-145 opens a named session.
    public func openSession(_ id: String) async {
        guard access.canOperate else { return }
        if stagedLaunch?.terminalID != id {
            stagedLaunch = nil
            didCommitStagedLaunch = false
        }
        do { loadState = .loaded(Self.clampedSnapshot(try await client.openTerminal(threadID: clientThreadID, terminalID: id))) }
        catch { bannerMessage = error.localizedDescription }
    }

    /// Commits a newly opened TUI snapshot into the terminal store and active view state (`U-P1-4`).
    func applyOpenedTuiSnapshot(_ snapshot: TerminalSnapshot) {
        bannerMessage = nil
        let clamped = Self.clampedSnapshot(snapshot)
        terminalStore.syncSnapshot(clamped)
        loadState = .loaded(clamped)
    }

    @ObservationIgnored private var inputTail: Task<Void, Never>?
    /// The most terminal actions that may wait behind a slow write. RN's action chain has no bound
    /// (ThreadTerminalRouteScreen.tsx:489-509); this keeps a stalled host from collecting input without end.
    static let inputQueueLimit = 256
    @ObservationIgnored private var queuedInputCount = 0

    /// Runs terminal writes one after another in the order they were asked for: keyboard text, toolbar keys and
    /// compose share this queue (RN serializes toolbar actions, ThreadTerminalRouteScreen.tsx:739-742).
    /// The work is tied to the terminal that was active when it was asked for; if another terminal is active by the
    /// time it runs, it is dropped and `onDropped` runs instead (RN checks its target token,
    /// ThreadTerminalRouteScreen.tsx:489-509). Past `inputQueueLimit` waiting actions, new work is refused with the
    /// queue-full banner and `onDropped` runs.
    public func enqueueInput(
        onDropped: (@MainActor () -> Void)? = nil,
        _ work: @escaping @MainActor () async -> Void
    ) {
        guard queuedInputCount < Self.inputQueueLimit else {
            bannerMessage = TerminalL10n.string(.inputQueueFull)
            onDropped?()
            return
        }
        queuedInputCount += 1
        let target = activeSession?.sessionID
        let previous = inputTail
        inputTail = Task { @MainActor [weak self] in
            await previous?.value
            guard let self else {
                onDropped?()
                return
            }
            defer { self.queuedInputCount -= 1 }
            guard self.activeSession?.sessionID == target else {
                onDropped?()
                return
            }
            await work()
        }
    }

    /// Waits until every queued write has run (tests).
    func drainInput() async {
        await inputTail?.value
    }

    /// RN terminalInput.ts:52-74 applies a modifier to the next PTY write, including paste.
    @discardableResult
    public func writeTerminal(_ text: String) async -> Bool {
        await writeTerminal(text, applyingModifier: true)
    }

    @discardableResult
    func writeTerminal(_ text: String, applyingModifier: Bool) async -> Bool {
        guard !text.isEmpty else { return false }
        guard access.canOperate, let session = activeSession else {
            bannerMessage = TerminalL10n.string(.inputUnavailable)
            return false
        }
        guard !isRestarting || reconnectingSessionID != session.sessionID else {
            bannerMessage = TerminalL10n.string(.restartingWait)
            return false
        }
        let payload: String
        let pasteModifier: TerminalPendingModifier.Modifier = access.isMac ? .meta : .ctrl
        if applyingModifier, pendingModifier.pending == pasteModifier, text.lowercased() == "v" {
            pendingModifier = TerminalPendingModifier()
            #if canImport(UIKit)
            guard let clipboard = UIPasteboard.general.string, !clipboard.isEmpty else { return false }
            payload = terminalPlainPaste(clipboard)
            #else
            bannerMessage = "Clipboard paste is unavailable."
            return false
            #endif
        } else {
            payload = applyingModifier ? pendingModifier.consume(text) : text
        }
        if session.status == .reconnecting || reconnectingSessionID == session.sessionID ||
            !(reconnectingInputs[session.sessionID]?.isEmpty ?? true) {
            let count = reconnectingInputs[session.sessionID, default: []].reduce(0) { $0 + $1.utf8.count }
            guard count + payload.utf8.count <= 65536 else {
                bannerMessage = TerminalL10n.string(.inputQueueFull)
                return false
            }
            reconnectingInputs[session.sessionID, default: []].append(payload)
            return true
        }
        guard session.status.isInteractive else {
            bannerMessage = TerminalL10n.string(.inputUnavailable)
            return false
        }
        await enqueueSessionOperation(sessionID: session.sessionID, kind: .input(payload: payload))
        return bannerMessage == nil
    }

    /// Sends the terminal's own answer to a program's query. Unlike typing it never waits for a reconnect or a restart: by then
    /// the program that asked may be gone and the shell would read the answer as a command.
    func sendQueryReply(_ reply: String, forSessionID id: String) {
        guard let asked = activeSession, asked.sessionID == id, takesQueryReplies(asked) else { return }
        enqueueInput { [weak self] in
            guard let self, let now = self.activeSession, now.sessionID == id,
                  now.reconnectGeneration == asked.reconnectGeneration, self.takesQueryReplies(now) else { return }
            await self.enqueueSessionOperation(sessionID: id, kind: .input(payload: reply))
        }
    }

    private func takesQueryReplies(_ session: TerminalSessionItem) -> Bool {
        access.canOperate && session.status == .running && reconnectingSessionID != session.sessionID
            && (reconnectingInputs[session.sessionID]?.isEmpty ?? true)
    }

    /// RN TerminalHeader.tsx:71-88 adjusts the persistent size in half-point steps. The sum runs inside the update,
    /// which loads the saved size first when the app has only just started.
    public func adjustTextSize(_ amount: Double) {
        preferences.update {
            $0.terminalFontSize = SettingsAppearanceMath.snapTerminal($0.resolvedTerminalFontSize + amount)
        }
    }

    /// Moves a size chosen in an earlier build's terminal into Settings once. A size chosen in Settings wins.
    public func adoptLegacyTextSize(from legacy: TerminalTextSize = TerminalTextSize()) async {
        guard let old = legacy.stored else { return }
        await preferences.waitUntilHydrated()
        preferences.update { $0.terminalFontSize = $0.terminalFontSize ?? old }
        legacy.removeStored()
    }

    /// RN ThreadTerminalRouteScreen.tsx:600 fits the shared PTY to the phone.
    public func fitTerminal(cols: Int, rows: Int) async {
        guard access.canOperate, let id = activeSession?.sessionID else { return }
        pendingFit = nil
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000))
        _ = terminalStore.requestResize(sessionID: id, cols: cols, rows: rows, nowMs: nowMs)
        _ = terminalStore.flushDueResizes(nowMs: nowMs &+ 1_000)
        do { replaceSession(try await client.resizeTerminal(sessionID: id, cols: cols, rows: rows)) }
        catch { bannerMessage = error.localizedDescription }
    }

    /// RN terminalClose.ts:38-57 reports close failures separately from input errors.
    public func closeTerminal() async {
        guard access.canOperate, !isClosing, let session = activeSession else { return }
        let id = session.sessionID
        isClosing = true
        defer { isClosing = false }
        // The answer lists every terminal of every computer. Only this thread's on this computer belong here.
        let kept = siblings(of: id).filter { $0.sessionID != id }
        let next = previousLiveTerminalId(sessions: kept, exited: id)
        do {
            let answer = try await client.closeTerminalSession(sessionID: id)
            let closed = Self.clampedSnapshot(TerminalSnapshot(
                revision: answer.revision, activeSessionID: next ?? kept.first?.sessionID,
                resizeDebounceMs: snapshot?.resizeDebounceMs ?? answer.resizeDebounceMs, sessions: kept
            ))
            _ = terminalStore.closeSession(sessionID: id)
            terminalStore.syncSnapshot(closed)
            loadState = .loaded(closed)
            reconnectingInputs.removeValue(forKey: id)
            if stagedLaunch?.terminalID == id {
                stagedLaunch = nil
                didCommitStagedLaunch = false
            }
        }
        catch { closeFailed = true; return }
        // The Threads list behind this screen drops the row now.
        NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: session)
        // RN `onClosed: exitNavigation.exited` (ThreadTerminalRouteScreen.tsx:681).
        if let next { await openSession(next) } else { exitRequested = true }
    }

    /// Serializes scrollback clears with input writes per session so a late clear never erases subsequent output
    /// and a stale input never resurrects cleared lines.
    public func clearScrollback() async {
        guard let session = activeSession else { return }
        await enqueueSessionOperation(sessionID: session.sessionID, kind: .clearScrollback)
    }

    private func updatingSession(
        _ session: TerminalSessionItem,
        status: TerminalStatus? = nil,
        exitCode: Int?? = nil,
        dimensions: TerminalDimensions? = nil,
        reconnectGeneration: UInt64? = nil,
        cursor: TerminalCursor? = nil,
        syncStore: Bool = true
    ) -> TerminalSessionItem {
        let updated = TerminalSessionItem(
            sessionID: session.sessionID,
            environmentID: session.environmentID,
            threadID: session.threadID,
            cwd: session.cwd,
            worktreePath: session.worktreePath,
            status: status ?? session.status,
            exitCode: exitCode ?? session.exitCode,
            dimensions: dimensions ?? session.dimensions,
            metadata: session.metadata,
            reconnectGeneration: reconnectGeneration ?? session.reconnectGeneration,
            cursor: cursor ?? session.cursor,
            outputLines: session.outputLines
        )
        if syncStore { terminalStore.upsertSession(updated) }
        return updated
    }

    /// P1-13: Applies live `terminal_resized`, `terminal_status`, `terminal_exited`, `terminal_resume`,
    /// and transport disconnect/reconnect events directly onto the active session state.
    public func applyLiveLifecycleEvent(
        _ event: LiveTerminalLifecycleEvent,
        forSessionID sourceSessionID: String? = nil
    ) {
        guard let session = activeSession else { return }
        if let sourceSessionID, sourceSessionID != session.sessionID { return }
        switch event {
        case .resized(let cols, let rows, _):
            guard cols > 0, rows > 0 else { return }
            replaceSession(updatingSession(session, dimensions: TerminalDimensions(cols: cols, rows: rows)))

        case .statusChanged(let status, let exitCode):
            if status == .exited, reconnectingSessionID == session.sessionID { return }
            isTransportReconnecting = (status == .reconnecting)
            let resolvedExit: Int? = (status == .running || status == .starting || status == .reconnecting)
                ? nil : (exitCode ?? session.exitCode)
            let updated = updatingSession(session, status: status, exitCode: .some(resolvedExit))
            replaceSession(updated)
            if status == .running { flushQueuedReconnectInputs(for: updated.sessionID) }

        case .exited(_, let exitCode):
            if reconnectingSessionID == session.sessionID { return }
            isTransportReconnecting = false
            let exitedID = session.sessionID
            terminalStore.markExited(sessionID: exitedID, generation: session.reconnectGeneration, exitCode: exitCode ?? session.exitCode)
            replaceSession(updatingSession(session, status: .exited, exitCode: .some(exitCode ?? session.exitCode), syncStore: false))
            Task { @MainActor [weak self] in await self?.sessionExited(id: exitedID) }

        case .resumed(let cursor, _):
            let nextStatus: TerminalStatus = session.status == .reconnecting ? .running : session.status
            let syncToStore: Bool
            if nextStatus == .running {
                isTransportReconnecting = false
                terminalStore.completeReconnect(sessionID: session.sessionID, generation: session.reconnectGeneration, cursor: cursor)
                syncToStore = false
            } else {
                syncToStore = true
            }
            let updated = updatingSession(session, status: nextStatus, cursor: cursor, syncStore: syncToStore)
            replaceSession(updated)
            if nextStatus == .running { flushQueuedReconnectInputs(for: updated.sessionID) }

        case .transportDisconnected:
            guard session.status != .exited && session.status != .closed else { return }
            isTransportReconnecting = true
            let nextGeneration = session.reconnectGeneration &+ 1
            terminalStore.beginReconnect(sessionID: session.sessionID, newGeneration: nextGeneration)
            replaceSession(updatingSession(
                session,
                status: .reconnecting,
                exitCode: .some(nil),
                reconnectGeneration: nextGeneration,
                syncStore: false
            ))

        case .transportReconnected:
            isTransportReconnecting = false
            guard session.status == .reconnecting else { return }
            terminalStore.completeReconnect(sessionID: session.sessionID, generation: session.reconnectGeneration, cursor: session.cursor)
            let updated = updatingSession(session, status: .running, exitCode: .some(nil), syncStore: false)
            replaceSession(updated)
            flushQueuedReconnectInputs(for: updated.sessionID)
        }
    }

    private func flushQueuedReconnectInputs(for sessionID: String) {
        guard let queued = reconnectingInputs.removeValue(forKey: sessionID), !queued.isEmpty else { return }
        for payload in queued {
            enqueueInput { [weak self] in
                guard let self else { return }
                await self.enqueueSessionOperation(sessionID: sessionID, kind: .input(payload: payload))
            }
        }
    }

    public func reconnectActiveSession() async {
        guard let session = activeSession, !isReconnecting else { return }
        isReconnecting = true
        reconnectingSessionID = session.sessionID
        defer { isReconnecting = false; reconnectingSessionID = nil }
        await enqueueSessionOperation(sessionID: session.sessionID, kind: .reconnect)
    }

    /// Ends the terminal the person confirmed and starts it again (web TerminalsMode.tsx restart). Its exit does not
    /// leave the screen while the new one opens. Nothing happens when another terminal is on screen by then.
    public func restartTerminal(id: String) async {
        guard access.canOperate, !isReconnecting, activeSession?.sessionID == id else { return }
        isReconnecting = true
        isRestarting = true
        reconnectingSessionID = id
        pendingModifier = TerminalPendingModifier()
        defer { isReconnecting = false; isRestarting = false; reconnectingSessionID = nil }
        await enqueueSessionOperation(sessionID: id, kind: .restart)
    }

    private func enqueueSessionOperation(sessionID: String, kind: SessionOperationKind) async {
        if case .input = kind {
            activeInputOperations += 1
            isSendingInput = true
        }
        defer {
            if case .input = kind {
                activeInputOperations = max(0, activeInputOperations - 1)
                isSendingInput = activeInputOperations > 0
            }
        }

        if drainingSessionIDs.contains(sessionID) {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                pendingOperationsBySession[sessionID, default: []].append(
                    QueuedSessionOperation(kind: kind, continuation: continuation)
                )
            }
            return
        }

        drainingSessionIDs.insert(sessionID)
        defer {
            drainingSessionIDs.remove(sessionID)
            if pendingOperationsBySession[sessionID]?.isEmpty == true {
                pendingOperationsBySession.removeValue(forKey: sessionID)
            }
        }

        await executeSessionOperation(sessionID: sessionID, kind: kind)

        while var queue = pendingOperationsBySession[sessionID], !queue.isEmpty {
            let next = queue.removeFirst()
            pendingOperationsBySession[sessionID] = queue
            await executeSessionOperation(sessionID: sessionID, kind: next.kind)
            next.continuation.resume()
        }
    }

    private func executeSessionOperation(sessionID: String, kind: SessionOperationKind) async {
        guard sessions.contains(where: { $0.sessionID == sessionID }) else { return }
        switch kind {
        case .input(let payload):
            if activeSession?.sessionID == sessionID {
                bannerMessage = nil
            }
            do {
                let updated = try await client.sendTerminalInput(sessionID: sessionID, input: payload)
                replaceSession(updated)
            } catch {
                if activeSession?.sessionID == sessionID {
                    bannerMessage = error.localizedDescription
                }
            }

        case .clearScrollback:
            if activeSession?.sessionID == sessionID {
                bannerMessage = nil
            }
            do {
                let updated = try await client.clearTerminalScrollback(sessionID: sessionID)
                replaceSession(updated)
                if activeSession?.sessionID == sessionID {
                    bannerMessage = TerminalL10n.format(.clearedScrollback, updated.metadata.title)
                }
            } catch {
                if activeSession?.sessionID == sessionID {
                    bannerMessage = error.localizedDescription
                }
            }

        case .reconnect:
            if activeSession?.sessionID == sessionID {
                bannerMessage = nil
            }
            do {
                let updated = try await client.reconnectTerminalSession(sessionID: sessionID)
                let activeID = updated.sessionID
                // P0-14: `terminal_restart` allocates a new `terminalId`; replace the old session in-place,
                // update `activeSessionID`, and migrate queued reconnect inputs to the new terminal ID.
                if activeID != sessionID, let queued = reconnectingInputs.removeValue(forKey: sessionID) {
                    reconnectingInputs[activeID, default: []].insert(contentsOf: queued, at: 0)
                }
                replaceSession(updated, replacingSessionID: sessionID)
                while let payload = reconnectingInputs[activeID]?.first {
                    let sent = try await client.sendTerminalInput(sessionID: activeID, input: payload)
                    reconnectingInputs[activeID]?.removeFirst()
                    replaceSession(sent)
                }
                reconnectingInputs.removeValue(forKey: activeID)
                if activeSession?.sessionID == activeID {
                    bannerMessage = TerminalL10n.format(.reconnected, updated.metadata.title, Int64(clamping: updated.reconnectGeneration))
                }
            } catch {
                if activeSession?.sessionID == sessionID {
                    bannerMessage = error.localizedDescription
                }
            }

        case .restart:
            let held = reconnectingInputs.removeValue(forKey: sessionID)
            do {
                let updated = try await client.reconnectTerminalSession(sessionID: sessionID)
                replaceSession(updated, replacingSessionID: sessionID)
                if activeSession?.sessionID == updated.sessionID {
                    bannerMessage = TerminalL10n.format(.restarted, updated.metadata.title)
                }
            } catch {
                await showFailedRestart(of: sessionID, held: held, message: error.localizedDescription)
            }
        }
    }

    /// The host closes the old terminal before it opens the new one, so a failure can leave neither. The list says which.
    /// A terminal that survived gets back the typing that waited for it.
    private func showFailedRestart(of id: String, held: [String]?, message: String) async {
        let listed = try? await client.loadTerminalSnapshot(threadID: clientThreadID)
        if let listed, !listed.sessions.contains(where: { $0.sessionID == id }),
           let gone = sessions.first(where: { $0.sessionID == id }) {
            replaceSession(updatingSession(gone, status: .exited))
        } else if let held {
            reconnectingInputs[id] = held
            if sessions.first(where: { $0.sessionID == id })?.status == .running { flushQueuedReconnectInputs(for: id) }
        }
        if activeSession?.sessionID == id { bannerMessage = message }
    }

    private func replaceSession(_ updated: TerminalSessionItem, replacingSessionID: String? = nil) {
        guard case .loaded(let snap) = loadState else { return }
        let matchID = replacingSessionID ?? updated.sessionID
        guard let existing = snap.sessions.first(where: { $0.sessionID == matchID }) else { return }
        let merged: TerminalSessionItem
        if updated.worktreePath == nil,
           let preservedWorktree = existing.worktreePath,
           LiveGoatCoreClient.normalizedTerminalPath(updated.cwd) == LiveGoatCoreClient.normalizedTerminalPath(existing.cwd) {
            merged = TerminalSessionItem(
                sessionID: updated.sessionID,
                environmentID: updated.environmentID,
                threadID: updated.threadID,
                cwd: updated.cwd,
                worktreePath: preservedWorktree,
                status: updated.status,
                exitCode: updated.exitCode,
                dimensions: updated.dimensions,
                metadata: updated.metadata,
                reconnectGeneration: updated.reconnectGeneration,
                cursor: updated.cursor,
                outputLines: updated.outputLines
            )
        } else {
            merged = updated
        }
        let clamped = Self.clampedSession(merged)
        let replaced = snap.sessions.map { $0.sessionID == matchID ? clamped : $0 }
        let nextActiveID: String? = {
            if let currentActive = snap.activeSessionID {
                return currentActive == matchID ? clamped.sessionID : currentActive
            }
            return clamped.sessionID
        }()
        if let staged = stagedLaunch, staged.terminalID == matchID, clamped.sessionID != matchID {
            stagedLaunch = (terminalID: clamped.sessionID, launch: staged.launch)
        }
        loadState = .loaded(
            TerminalSnapshot(
                revision: snap.revision + 1,
                activeSessionID: nextActiveID,
                resizeDebounceMs: snap.resizeDebounceMs,
                sessions: replaced
            )
        )
        if !didCommitStagedLaunch,
           let staged = stagedLaunch,
           clamped.sessionID == staged.terminalID,
           clamped.status == .running {
            didCommitStagedLaunch = true
            staged.launch.onOpened?()
        }
    }

    private func commitStagedLaunchIfRunning(in sessions: [TerminalSessionItem]) {
        guard !didCommitStagedLaunch,
              let staged = stagedLaunch,
              sessions.first(where: { $0.sessionID == staged.terminalID })?.status == .running else {
            return
        }
        didCommitStagedLaunch = true
        staged.launch.onOpened?()
    }
}

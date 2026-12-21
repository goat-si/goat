import Foundation

/// Live streaming delta/snapshot event loop extracted from `LiveGoatCoreClient+BotSession.swift`
/// so every file stays well under 800 lines.
extension LiveGoatCoreClient {
    public func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        AsyncThrowingStream { continuation in
            final class StreamState: @unchecked Sendable {
                private let lock = NSLock()
                var lastDeltaRevision: UInt64 = 0
                var activeRowID: String?
                var activeRowUTF16: Int = 0
                var knownRowIDs: Set<String> = []
                var pendingSnapshotTask: Task<Void, Never>?
                var observerToken: (any NSObjectProtocol)?

                func setObserver(_ token: any NSObjectProtocol) { lock.withLock { observerToken = token } }
                func tearDown() {
                    let (task, token) = lock.withLock { () -> (Task<Void, Never>?, (any NSObjectProtocol)?) in
                        defer { pendingSnapshotTask = nil; observerToken = nil }
                        return (pendingSnapshotTask, observerToken)
                    }
                    task?.cancel()
                    if let token { NotificationCenter.default.removeObserver(token) }
                }
                func replacePendingSnapshot(_ task: Task<Void, Never>) {
                    let previous = lock.withLock { () -> Task<Void, Never>? in
                        defer { pendingSnapshotTask = task }
                        return pendingSnapshotTask
                    }
                    previous?.cancel()
                }
                func recordSnapshot(_ snapshot: GoatBotChatSnapshot) {
                    lock.withLock {
                        let reconciled = LiveGoatCoreClient.reconcileStreamStateAfterSnapshot(
                            currentActiveRowID: activeRowID,
                            currentActiveRowUTF16: activeRowUTF16,
                            snapshot: snapshot
                        )
                        knownRowIDs = reconciled.knownRowIDs
                        activeRowID = reconciled.activeRowID
                        activeRowUTF16 = reconciled.activeRowUTF16
                    }
                }
                func withState<T>(_ body: (StreamState) -> T) -> T { lock.withLock { body(self) } }
            }

            let target: ConfirmedBotTarget
            do { target = try confirmedBotTarget(botID, thread: chatID) }
            catch { continuation.finish(throwing: error); return }

            let state = StreamState()
            let transportEnvID = target.transportEnvironmentID
            let botEnvID = target.botEnvironmentID
            let transportScoped = HostScopedThreadID.format(environmentID: transportEnvID, threadID: chatID)
            let botScoped = HostScopedThreadID.format(environmentID: botEnvID, threadID: chatID)

            let scheduleCoalescedSnapshot: @Sendable (UInt64) -> Void = { [weak self] delayNanoseconds in
                let reloadTask = Task { [weak self] in
                    if delayNanoseconds > 0 { try? await Task.sleep(nanoseconds: delayNanoseconds) }
                    guard let self, !Task.isCancelled else { return }
                    do {
                        let snapshot = try await self.goatBotLoadChat(botID: botID, chatID: chatID)
                        guard !Task.isCancelled else { return }
                        state.recordSnapshot(snapshot)
                        continuation.yield(.snapshot(snapshot))
                    } catch is CancellationError {
                    } catch {
                        GoatCoreLog.warning("goatBotChatEvents coalesced snapshot failed bot=\(botID)")
                    }
                }
                state.replacePendingSnapshot(reloadTask)
            }

            let token = NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: nil) { [weak self] note in
                guard let self else { return }
                let info = note.userInfo
                let postedThreadID = info?["threadId"] as? String
                let postedRawID = info?["rawThreadId"] as? String
                let postedEnvID = info?["environmentId"] as? String
                let matchesScoped = postedThreadID == transportScoped || postedThreadID == botScoped
                let matchesRaw = postedRawID == chatID && (postedEnvID == transportEnvID || postedEnvID == botEnvID)
                guard matchesScoped || matchesRaw else { return }

                if let deltaText = info?["deltaText"] as? String, let deltaIsFinal = info?["deltaIsFinal"] as? Bool {
                    let revision = (info?["deltaRevision"] as? UInt64) ?? (info?["deltaRevision"] as? NSNumber)?.uint64Value ?? 0
                    let rawItemID = (info?["deltaItemId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                    let offsetUTF16: Int? = (info?["deltaOffsetUtf16"] as? UInt64).map(Int.init)
                        ?? (info?["deltaOffsetUtf16"] as? NSNumber)?.intValue

                    let shouldSkip = state.withState { s -> Bool in
                        if revision > 0 && revision <= s.lastDeltaRevision { return true }
                        if revision > 0 { s.lastDeltaRevision = revision }
                        return false
                    }
                    if shouldSkip { return }

                    enum DeltaAction { case emit([GoatBotStreamEvent]), emitAndRefresh([GoatBotStreamEvent]), refreshOnly }

                    let currentActiveMarkdown: () -> String? = { [weak self] in
                        guard let self else { return nil }
                        return self.bridge.activeMarkdownSnapshot(environmentID: transportEnvID, threadID: chatID)
                            ?? (botEnvID != transportEnvID ? self.bridge.activeMarkdownSnapshot(environmentID: botEnvID, threadID: chatID) : nil)
                    }

                    let action: DeltaAction = state.withState { s in
                        var events: [GoatBotStreamEvent] = []
                        let rowID = (rawItemID?.isEmpty == false ? rawItemID! : nil) ?? s.activeRowID ?? "streaming-tail"
                        if !deltaText.isEmpty {
                            if s.activeRowID != rowID {
                                if rowID != "streaming-tail", s.knownRowIDs.remove("streaming-tail") != nil {
                                    events.append(.removeRow(rowID: "streaming-tail"))
                                }
                                events.append(.turnRunning(true))
                                events.append(.liveStatus(.working))
                                let alreadyKnown = s.knownRowIDs.contains(rowID)
                                let initialText: String
                                if let offsetUTF16, offsetUTF16 > 0 {
                                    guard let full = currentActiveMarkdown(), !full.isEmpty else { return .refreshOnly }
                                    initialText = full
                                } else {
                                    initialText = deltaText
                                }
                                if alreadyKnown {
                                    events.append(.replaceText(rowID: rowID, text: initialText))
                                } else {
                                    events.append(.insertRow(GoatBotChatRow(id: rowID, kind: .bot, text: initialText, createdAt: Date(), isStreaming: true)))
                                    s.knownRowIDs.insert(rowID)
                                }
                                s.activeRowID = rowID
                                s.activeRowUTF16 = initialText.utf16.count
                            } else if offsetUTF16 == nil || offsetUTF16 == s.activeRowUTF16 {
                                events.append(.appendText(rowID: rowID, offset: s.activeRowUTF16, text: deltaText))
                                s.activeRowUTF16 += deltaText.utf16.count
                            } else if let full = currentActiveMarkdown(), !full.isEmpty {
                                events.append(.replaceText(rowID: rowID, text: full))
                                s.activeRowUTF16 = full.utf16.count
                            } else {
                                return .refreshOnly
                            }
                        }
                        if deltaIsFinal {
                            if let finishedID = s.activeRowID { events.append(.finishRow(rowID: finishedID)) }
                            s.activeRowID = nil
                            s.activeRowUTF16 = 0
                            return .emitAndRefresh(events)
                        }
                        return .emit(events)
                    }

                    switch action {
                    case .emit(let events): for event in events { continuation.yield(event) }
                    case .emitAndRefresh(let events):
                        for event in events { continuation.yield(event) }
                        scheduleCoalescedSnapshot(80_000_000)
                    case .refreshOnly:
                        scheduleCoalescedSnapshot(80_000_000)
                    }
                    return
                }
                scheduleCoalescedSnapshot(80_000_000)
            }
            state.setObserver(token)
            continuation.onTermination = { _ in state.tearDown() }
        }
    }

    /// Reconciles streaming delta tracker state when a coalesced `.snapshot` arrives so a synthetic
    /// `"streaming-tail"` row in `snapshot` never replaces an already-active real `item-*` delta row ID
    /// (which would otherwise trigger `.removeRow("streaming-tail")` + `.insertRow(itemID)` -> `resync()` storms).
    static func reconcileStreamStateAfterSnapshot(
        currentActiveRowID: String?,
        currentActiveRowUTF16: Int,
        snapshot: GoatBotChatSnapshot
    ) -> (knownRowIDs: Set<String>, activeRowID: String?, activeRowUTF16: Int) {
        var nextKnown = Set(snapshot.rows.map(\.id))
        if let streaming = snapshot.rows.last(where: { $0.kind == .bot && $0.isStreaming }) {
            if streaming.id == "streaming-tail",
               let existingActive = currentActiveRowID,
               existingActive != "streaming-tail",
               !nextKnown.contains(existingActive) {
                nextKnown.remove("streaming-tail")
                nextKnown.insert(existingActive)
                return (
                    knownRowIDs: nextKnown,
                    activeRowID: existingActive,
                    activeRowUTF16: max(currentActiveRowUTF16, streaming.text.utf16.count)
                )
            }
            return (
                knownRowIDs: nextKnown,
                activeRowID: streaming.id,
                activeRowUTF16: streaming.text.utf16.count
            )
        }
        return (knownRowIDs: nextKnown, activeRowID: nil, activeRowUTF16: 0)
    }
}

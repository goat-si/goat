import Foundation
import Observation
import SwiftUI

// MARK: - Branch Models (`crates/goat2-contracts/src/branch.rs`)

public enum ThreadBranchExecutionMode: String, Sendable, Equatable {
    case nativeFork = "native_fork"
    case nativeResume = "native_resume"
    case contextCarryover = "context_carryover"
    case freshRoot = "fresh_root"
    case unknown

    public init(wireValue: String) {
        self = ThreadBranchExecutionMode(rawValue: wireValue.lowercased()) ?? .unknown
    }
}

public struct ThreadBranchSwitchResult: Sendable, Equatable {
    public let threadID: String
    public let seq: UInt64
    public let activeHeadRunID: String?
    public let executionMode: ThreadBranchExecutionMode
    public let switched: Bool
    public let inputID: String?

    public init(
        threadID: String,
        seq: UInt64,
        activeHeadRunID: String?,
        executionMode: ThreadBranchExecutionMode,
        switched: Bool,
        inputID: String? = nil
    ) {
        self.threadID = threadID
        self.seq = seq
        self.activeHeadRunID = activeHeadRunID
        self.executionMode = executionMode
        self.switched = switched
        self.inputID = inputID
    }
}

// MARK: - Protocol & Live Client RPCs (`rewind_branch`, `switch_branch`)

public protocol GoatThreadBranchClientProtocol: Sendable {
    func rewindThreadBranch(
        threadID: String,
        targetRunID: String,
        newText: String?
    ) async throws -> ThreadBranchSwitchResult

    func switchThreadBranch(
        threadID: String,
        targetRunID: String
    ) async throws -> ThreadBranchSwitchResult
}

extension LiveGoatCoreClient: GoatThreadBranchClientProtocol {
    /// Sends `ClientFrame::RewindBranch` (`phone_policy.rs:324-327`: paired phones MUST omit
    /// `machine` and `restoreCheckpointTurn`; remote-relayed threads fail closed).
    public func rewindThreadBranch(
        threadID: String,
        targetRunID: String,
        newText: String? = nil
    ) async throws -> ThreadBranchSwitchResult {
        let cleanRunID = targetRunID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Target run ID is required to rewind.")
        }
        let (envID, rawThreadID) = try resolveDirectLocalBranchTarget(threadID: threadID)
        var params: [String: Any] = [
            "threadId": rawThreadID,
            "targetRunId": cleanRunID,
        ]
        if let cleanText = newText?.trimmingCharacters(in: .whitespacesAndNewlines), !cleanText.isEmpty {
            params["newText"] = cleanText
        }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID,
            method: "rewind_branch",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let parsed = try Self.parseBranchSwitchedResult(rawJSON: raw, fallbackThreadID: rawThreadID)
        notifyThreadChanged(environmentID: envID, rawThreadID: rawThreadID)
        return parsed
    }

    /// Sends `ClientFrame::SwitchBranch` (`phone_policy.rs:328`: paired phones MUST omit `machine`).
    public func switchThreadBranch(
        threadID: String,
        targetRunID: String
    ) async throws -> ThreadBranchSwitchResult {
        let cleanRunID = targetRunID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Target run ID is required to switch branches.")
        }
        let (envID, rawThreadID) = try resolveDirectLocalBranchTarget(threadID: threadID)
        let params: [String: Any] = [
            "threadId": rawThreadID,
            "targetRunId": cleanRunID,
        ]
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: envID,
            method: "switch_branch",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let parsed = try Self.parseBranchSwitchedResult(rawJSON: raw, fallbackThreadID: rawThreadID)
        notifyThreadChanged(environmentID: envID, rawThreadID: rawThreadID)
        return parsed
    }

    private func resolveDirectLocalBranchTarget(threadID: String) throws -> (environmentID: String, rawThreadID: String) {
        let scoped = HostScopedThreadID.parse(threadID)
        let raw = scoped?.threadID ?? threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread identifier is required.")
        }
        if raw.hasPrefix("goat2-remote:") || threadID.contains("goat2-fleet-remote:") {
            throw GoatCoreError.rpcFailure(
                message: "Branch rewind and switching are only available on directly paired hosts."
            )
        }
        // A peer's thread can be listed without the prefix. The client's own routing says which machine owns it.
        guard isThreadOnPairedHost(threadID: threadID, machineID: nil) else {
            throw GoatCoreError.rpcFailure(
                message: "Branch rewind and switching are only available on directly paired hosts."
            )
        }
        let explicitEnv = scoped?.environmentID
        let envID = try resolveEnvironmentID(explicit: explicitEnv)
        let isDirectlyAttached: Bool = lock.withLock { socketIDByEnv[envID] != nil }
        guard isDirectlyAttached else {
            throw GoatCoreError.rpcFailure(
                message: "Branch rewind and switching require a direct connection to this thread's host."
            )
        }
        return (envID, raw)
    }

    /// True when the paired host itself owns the thread. phone_policy.rs:206-215 refuses branch frames that name a machine.
    func isThreadOnPairedHost(threadID: String, machineID: String?) -> Bool {
        guard !threadID.contains("goat2-remote:"), !threadID.contains("goat2-fleet-remote:"),
              let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return false }
        return target.remoteMachineWire == nil
    }

    /// The thread's loaded log lines, oldest first.
    func loadedThreadLines(threadID: String, machineID: String?) -> [[String: Any]] {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return [] }
        return historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)?.lines ?? []
    }

    /// Asks the thread's host once whether it serves rewind and branch switching. An older host leaves the flag out.
    func servesConversationBranching(threadID: String, machineID: String?) async -> Bool {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return false }
        let answers = openLiveSubscriptionStream(
            environmentID: target.transportEnvironmentID, subscribeType: "subscribe_host_status",
            subIDPrefix: "sub-branching", acceptedFrameTypes: ["host_status"]
        ) { _, _, _, root, _ in (root["conversationBranching"] as? Bool) ?? false }
        for await serves in answers { return serves }
        return false
    }

    private static func parseBranchSwitchedResult(
        rawJSON: String?,
        fallbackThreadID: String
    ) throws -> ThreadBranchSwitchResult {
        guard let rawJSON,
              let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            throw GoatCoreError.rpcFailure(message: "Invalid branch switch response from host.")
        }
        let payload = (root["value"] as? [String: Any]) ?? root
        let branchObj = (payload["branchSwitched"] as? [String: Any]) ?? payload
        let modeRaw = (branchObj["executionMode"] as? String) ?? "context_carryover"
        return ThreadBranchSwitchResult(
            threadID: (branchObj["threadId"] as? String) ?? fallbackThreadID,
            seq: LiveGoatCoreClientProjections.uint64Value(branchObj["seq"]) ?? 0,
            activeHeadRunID: (branchObj["activeHeadRunId"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            executionMode: ThreadBranchExecutionMode(wireValue: modeRaw),
            switched: (branchObj["switched"] as? Bool) ?? true,
            inputID: (branchObj["inputId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        )
    }
}

protocol MobileThreadBranchForwarding: GoatCoreClientProtocol, GoatThreadBranchClientProtocol {}
extension CutoverGatedGoatCoreClient: MobileThreadBranchForwarding {}
extension DeferredLiveGoatCoreClient: MobileThreadBranchForwarding {}

extension MobileThreadBranchForwarding {
    public func rewindThreadBranch(
        threadID: String,
        targetRunID: String,
        newText: String?
    ) async throws -> ThreadBranchSwitchResult {
        try await mobileLiveClient(self).rewindThreadBranch(
            threadID: threadID,
            targetRunID: targetRunID,
            newText: newText
        )
    }

    public func switchThreadBranch(
        threadID: String,
        targetRunID: String
    ) async throws -> ThreadBranchSwitchResult {
        try await mobileLiveClient(self).switchThreadBranch(
            threadID: threadID,
            targetRunID: targetRunID
        )
    }
}

// MARK: - ThreadDetailViewModel Branch Controller & Extension

@Observable
@MainActor
public final class ThreadBranchState {
    public internal(set) var isBranchMutating = false
    public internal(set) var lastBranchResult: ThreadBranchSwitchResult?
    public internal(set) var lastBranchError: String?
    public var pendingRewindRunID: String?
    public var rewindEditedText: String = ""
    @ObservationIgnored var composerMentions = ComposerMentionText()
    var projection = ThreadBranchProjection.empty
    /// The paired host owns this thread, rather than a peer it relays to.
    var isDirectHostThread = false
    var hostSupportsBranching = false
    @ObservationIgnored var lastVisible: (input: ThreadDetailSnapshot, projection: ThreadBranchProjection, output: ThreadDetailSnapshot)?

    public init() {}
}

@MainActor
extension ThreadDetailViewModel {
    private static let branchStates = ThreadDetailSideStates { ThreadBranchState() }

    public var branchState: ThreadBranchState { Self.branchStates.state(for: self) }

    /// Whether Edit and the switcher show at all: the thread's own host serves branching and is connected.
    var canShowBranchControls: Bool {
        client is any GoatThreadBranchClientProtocol && branchState.isDirectHostThread && branchState.hostSupportsBranching
            && !isMachineOffline
    }

    /// Whether they can be used now. They stay visible but disabled while a turn runs, as on the web.
    public var canUseBranchControls: Bool {
        canShowBranchControls && !isStreamingActive && !branchState.isBranchMutating && !isRevertingCheckpoint
    }

    func refreshBranchProjection() async {
        _ = await ThreadDetailLiveAccess.states.state(for: self).resolve(client)
        applyBranchProjection()
    }

    /// Reads the loaded log again. Cheap: at most one cached page of lines.
    func applyBranchProjection() {
        guard let live = ThreadDetailLiveAccess.states.state(for: self).client else { return }
        let state = branchState
        let scopedID = inlineDiffScopedThreadID
        let next = ThreadBranchProjection.project(lines: live.loadedThreadLines(threadID: scopedID, machineID: machineID))
        if state.projection != next { state.projection = next }
        let isDirect = live.isThreadOnPairedHost(threadID: scopedID, machineID: machineID)
        if state.isDirectHostThread != isDirect { state.isDirectHostThread = isDirect }
    }

    func refreshBranchSupport() async {
        guard let live = await ThreadDetailLiveAccess.states.state(for: self).resolve(client) else { return }
        let scopedID = inlineDiffScopedThreadID
        guard live.isThreadOnPairedHost(threadID: scopedID, machineID: machineID) else { return }
        let serves = await live.servesConversationBranching(threadID: scopedID, machineID: machineID)
        guard !Task.isCancelled else { return }
        branchState.hostSupportsBranching = serves
    }

    /// Pages back until the active branch's own turns are loaded. Stops when the host or the phone's page cache has no more.
    func loadActiveBranch() async {
        while branchState.projection.isActiveBranchMissing, hasMoreHistory, !Task.isCancelled {
            guard await loadOlderHistory() else { return }
            await refreshBranchProjection()
        }
    }

    /// The feed's messages on the active branch, queued ones last.
    var branchVisibleMessages: [ThreadMessageItem] { feedDetail.map(branchVisibleDetail)?.messages ?? [] }

    /// Keeps the last result, so scrolling and typing hand the feed the same arrays instead of filtering again.
    func branchVisibleDetail(_ detail: ThreadDetailSnapshot) -> ThreadDetailSnapshot {
        let state = branchState
        let projection = state.projection
        guard projection.hasBranches else { return detail }
        if let last = state.lastVisible, last.projection == projection, last.input == detail { return last.output }
        let output = projection.visible(detail)
        state.lastVisible = (detail, projection, output)
        return output
    }

    /// The run an edit of this message replaces, or nil when the message cannot be edited here.
    func branchEditRunID(forMessageID id: String) -> String? {
        let projection = branchState.projection
        guard canShowBranchControls, projection.editableMessageIDs.contains(id),
              let runID = projection.runIDByMessageID[id], !projection.hiddenRunIDs.contains(runID) else { return nil }
        return runID
    }

    func branchSiblings(forMessageID id: String) -> ThreadBranchSiblings? {
        let projection = branchState.projection
        guard canShowBranchControls, !projection.steerMessageIDs.contains(id), let runID = projection.runIDByMessageID[id] else { return nil }
        return projection.siblingsByRunID[runID]
    }

    public func beginRewindEdit(targetRunID: String, originalText: String) {
        guard canUseBranchControls else { return }
        branchState.lastBranchError = nil
        branchState.pendingRewindRunID = targetRunID
        branchState.rewindEditedText = ThreadUserMessageText.draft(originalText)
    }

    public func cancelRewindEdit() {
        guard !branchState.isBranchMutating else { return }
        branchState.pendingRewindRunID = nil
        branchState.rewindEditedText = ""
        branchState.lastBranchError = nil
    }

    @discardableResult
    public func rewindBranch(
        targetRunID: String,
        newText: String? = nil
    ) async -> ThreadBranchSwitchResult? {
        let state = branchState
        guard !state.isBranchMutating, !isRevertingCheckpoint, !isStreamingActive else { return nil }
        guard let branchClient = client as? any GoatThreadBranchClientProtocol else {
            let msg = "Branch rewind is unavailable on this host."
            state.lastBranchError = msg
            sessionActionAlert = ComposerAlert(title: ThreadBranchL10n.rewindFailed(GoatL10n.activeLocale), message: msg)
            return nil
        }
        state.isBranchMutating = true
        state.lastBranchError = nil
        defer { state.isBranchMutating = false }
        do {
            let result = try await branchClient.rewindThreadBranch(
                threadID: inlineDiffScopedThreadID,
                targetRunID: targetRunID,
                newText: newText.map { ComposerContextSerializer.prepareForSend(text: $0).text }
            )
            state.lastBranchResult = result
            state.pendingRewindRunID = nil
            state.rewindEditedText = ""
            await refreshSilently()
            await refreshBranchProjection()
            return result
        } catch {
            let msg = GoatCoreError.userFacingMessage(for: error, fallback: ThreadBranchL10n.rewindFailed(GoatL10n.activeLocale))
            state.lastBranchError = msg
            // The edit sheet shows the error itself. An alert would sit behind it.
            if state.pendingRewindRunID == nil {
                sessionActionAlert = ComposerAlert(title: ThreadBranchL10n.rewindFailed(GoatL10n.activeLocale), message: msg)
            }
            return nil
        }
    }

    @discardableResult
    public func switchBranch(targetRunID: String) async -> ThreadBranchSwitchResult? {
        let state = branchState
        guard !state.isBranchMutating, !isRevertingCheckpoint, !isStreamingActive else { return nil }
        guard let branchClient = client as? any GoatThreadBranchClientProtocol else {
            let msg = "Branch switching is unavailable on this host."
            state.lastBranchError = msg
            sessionActionAlert = ComposerAlert(title: ThreadBranchL10n.switchFailed(GoatL10n.activeLocale), message: msg)
            return nil
        }
        state.isBranchMutating = true
        state.lastBranchError = nil
        defer { state.isBranchMutating = false }
        do {
            let result = try await branchClient.switchThreadBranch(
                threadID: inlineDiffScopedThreadID,
                targetRunID: targetRunID
            )
            state.lastBranchResult = result
            await refreshSilently()
            await refreshBranchProjection()
            return result
        } catch {
            let msg = GoatCoreError.userFacingMessage(for: error, fallback: ThreadBranchL10n.switchFailed(GoatL10n.activeLocale))
            state.lastBranchError = msg
            sessionActionAlert = ComposerAlert(title: ThreadBranchL10n.switchFailed(GoatL10n.activeLocale), message: msg)
            return nil
        }
    }
}

// MARK: - Branch Switcher Pill UI (`< 1 / 2 >`)

public struct ThreadBranchSwitcherPillView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let siblings: [String]
    let currentIndex: Int
    let isBusy: Bool
    let onSwitch: (String) -> Void

    public init(
        siblings: [String],
        currentIndex: Int,
        isBusy: Bool,
        onSwitch: @escaping (String) -> Void
    ) {
        self.siblings = siblings
        self.currentIndex = currentIndex
        self.isBusy = isBusy
        self.onSwitch = onSwitch
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        if siblings.count > 1, siblings.indices.contains(currentIndex) {
            HStack(spacing: 4) {
                Button {
                    let prev = currentIndex - 1
                    if siblings.indices.contains(prev) { onSwitch(siblings[prev]) }
                } label: {
                    Image(systemName: "chevron.left")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(currentIndex > 0 ? palette.foreground.color : palette.foregroundMuted.color.opacity(0.4))
                        .frame(width: 22, height: 22)
                        .contentShape(Rectangle().inset(by: -11))
                }
                .disabled(isBusy || currentIndex <= 0)
                .accessibilityLabel(isKo ? "이전 분기" : "Previous branch")

                Text("\(currentIndex + 1) / \(siblings.count)")
                    .font(.caption2.weight(.medium).monospacedDigit())
                    .foregroundStyle(palette.foregroundMuted.color)

                Button {
                    let next = currentIndex + 1
                    if siblings.indices.contains(next) { onSwitch(siblings[next]) }
                } label: {
                    Image(systemName: "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(currentIndex + 1 < siblings.count ? palette.foreground.color : palette.foregroundMuted.color.opacity(0.4))
                        .frame(width: 22, height: 22)
                        .contentShape(Rectangle().inset(by: -11))
                }
                .disabled(isBusy || currentIndex + 1 >= siblings.count)
                .accessibilityLabel(isKo ? "다음 분기" : "Next branch")
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(palette.card.color)
            .clipShape(Capsule())
            .buttonStyle(.plain)
        }
    }
}

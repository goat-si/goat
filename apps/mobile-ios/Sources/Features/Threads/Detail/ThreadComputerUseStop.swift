import Observation
import SwiftUI

/// The computer use call a thread is running now (RN `findActiveThreadAutomation`, `MobileAutomationStrip.tsx`).
struct ThreadComputerUseActivity: Equatable {
    let itemID: String
    /// The app or site the host named.
    let target: String?

    /// The newest running call. The feed names the target; the host's running items also cover tools the feed draws plainly.
    static func current(feed: ThreadFeedSource?, running items: [LiveRunningToolItem] = []) -> Self? {
        for case .activity(let activity) in (feed?.entries ?? []).reversed() {
            if let cell = activity.screenCell, cell.status == .running { return Self(itemID: activity.id, target: cell.shownTargetLabel) }
        }
        return items.last { $0.completedSeq == nil && usesComputer($0.item) }.map { Self(itemID: $0.itemID, target: nil) }
    }

    static func usesComputer(_ item: [String: Any]) -> Bool {
        if item["type"] as? String == "screen_cell" { return true }
        let tool = ((item["toolName"] as? String) ?? "").lowercased()
        if tool.range(of: #"screen[._]run|cua[-_]driver|cua_repl|(^|goat(__|[-_.:/ ]))preview[._]"#, options: .regularExpression) != nil { return true }
        guard tool.hasSuffix("goat_call") else { return false }
        let input = item["input"] as? [String: Any]
        let call = (input?["arguments"] as? [String: Any]) ?? input
        let path = (call?["path"] as? String) ?? ""
        return path.hasPrefix("screen.") || path.hasPrefix("preview.") || path == "surface.screen_run"
    }
}

/// Stops all computer use on the thread's computer, and remembers that it did until that computer resumes.
@Observable
@MainActor
final class ThreadComputerUseStopModel {
    private(set) var isStopping = false
    private(set) var errorMessage: String?
    /// The call that was running when this phone stopped it.
    private(set) var stoppedItemID: String?
    private var hostConfirmedStop = false

    /// `hostStopped` is nil for a computer reached through a hub, which does not report it.
    func isStopped(activity: ThreadComputerUseActivity?, hostStopped: Bool?) -> Bool {
        if let hostStopped, hostStopped { return stoppedItemID != nil || activity != nil }
        guard let stoppedItemID else { return false }
        // Resumed there, or a later call runs again.
        return !hostConfirmedStop && (activity == nil || activity?.itemID == stoppedItemID)
    }

    /// Notes what the computer reports, so a resume there ends the notice here.
    func observe(hostStopped: Bool?) {
        guard stoppedItemID != nil, let hostStopped else { return }
        if hostStopped { hostConfirmedStop = true } else if hostConfirmedStop { forget() }
    }

    /// A finished run leaves nothing to say.
    func forget() {
        stoppedItemID = nil
        hostConfirmedStop = false
        errorMessage = nil
    }

    func stop(_ activity: ThreadComputerUseActivity, locale: Locale, send: () async throws -> Void) async {
        guard !isStopping else { return }
        isStopping = true
        errorMessage = nil
        defer { isStopping = false }
        do {
            try await send()
            hostConfirmedStop = false
            stoppedItemID = activity.itemID
        } catch {
            let failed = ThreadComputerUseL10n.stopFailed(locale)
            let reason = (error as? RemoteBrowserServiceError)?.message ?? GoatCoreError.userFacingMessage(for: error, fallback: "")
            errorMessage = reason.isEmpty ? failed : "\(failed) \(reason)"
        }
    }
}

extension LiveGoatCoreClient {
    struct ComputerUseStopState: Equatable, Sendable {
        var canStop = false
        var hostStopped: Bool?
    }

    func computerUseStopState(threadID: String, machineID: String?) -> ComputerUseStopState {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return .init() }
        let environmentID = target.transportEnvironmentID
        let isConnected = lock.withLock { socketIDByEnv[environmentID] != nil }
        let capabilities = frames.livePreview.capabilities(for: environmentID, isConnected: isConnected)
        return ComputerUseStopState(
            canStop: capabilities.computerUseStop && capabilities.canOperate,
            hostStopped: target.remoteMachineNodeID == nil ? frames.livePreview.computerUseEmergencyStopped(for: environmentID) : nil
        )
    }

    func runningToolItems(threadID: String, machineID: String?) -> [LiveRunningToolItem] {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return [] }
        return frames.botSettings.runtimeStore.runningToolItems(
            environmentID: target.logicalEnvironmentID, rawThreadID: target.wireThreadID
        )
    }
}

extension ThreadComputerUseStopModel {
    /// What the status line says about the computer. Nothing while it cannot be stopped from here, as the strip did before.
    func status(activity: ThreadComputerUseActivity?, state: LiveGoatCoreClient.ComputerUseStopState) -> ThreadStatusLine.ComputerUse? {
        if isStopped(activity: activity, hostStopped: state.hostStopped) { return .stopped }
        guard let activity, state.canStop else { return nil }
        return .active(target: activity.target)
    }
}

/// Reads the thread's computer use for the status line and its sheet, and stops it with one tap.
@MainActor
struct ThreadComputerUseProbe {
    let viewModel: ThreadDetailViewModel

    var isRunning: Bool { viewModel.isStreamingActive || viewModel.runState.canStop }

    private var live: LiveGoatCoreClient? { ThreadDetailViewModel.readyLiveClient(viewModel.client) }

    var activity: ThreadComputerUseActivity? {
        guard isRunning else { return nil }
        return ThreadComputerUseActivity.current(
            feed: viewModel.feedDetail?.feed,
            running: live?.runningToolItems(threadID: viewModel.threadID, machineID: viewModel.machineID) ?? []
        )
    }

    var state: LiveGoatCoreClient.ComputerUseStopState {
        live?.computerUseStopState(threadID: viewModel.threadID, machineID: viewModel.machineID) ?? .init()
    }

    func stop(_ model: ThreadComputerUseStopModel, locale: Locale) async {
        guard let activity else { return }
        GoatHaptics.shared.trigger(.selectionTick)
        let client = viewModel.client, threadID = viewModel.threadID, machineID = viewModel.machineID
        await model.stop(activity, locale: locale) {
            try await mobileLiveClient(client).liveViewStopComputerUse(
                environmentID: machineID, surface: .desktop, threadID: threadID, reason: RemoteBrowserSurface.desktop.stopReason
            )
        }
    }
}

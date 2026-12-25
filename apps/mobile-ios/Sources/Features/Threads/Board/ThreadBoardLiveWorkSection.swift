import Foundation
import Observation
import SwiftUI

/// The thread behind one board member and the run it shows now.
public struct ThreadBoardLiveWorkTarget: Sendable, Equatable {
    public let memberID: String
    public let environmentID: String
    public let threadID: String
    public let activeRunID: String?
    /// False for a thread on a machine this phone does not know, where there is nothing to open.
    public let canOpen: Bool
    public let canStop: Bool
    public let canForceStop: Bool

    public init(
        memberID: String,
        environmentID: String,
        threadID: String,
        activeRunID: String?,
        canOpen: Bool = true,
        canStop: Bool,
        canForceStop: Bool
    ) {
        self.memberID = memberID
        self.environmentID = environmentID
        self.threadID = threadID
        self.activeRunID = activeRunID
        self.canOpen = canOpen
        self.canStop = canStop
        self.canForceStop = canForceStop
    }
}

public enum ThreadBoardLiveWorkError: Error, LocalizedError, Sendable, Equatable {
    /// The run on screen ended or another one started, so stopping now would hit work the person did not pick.
    case runChanged

    public var errorDescription: String? { GoatL10n.sourceText("This thread's work changed. Check it and try again.") }
}

/// Member thread control of a board service. A service without it shows no Manage live work.
public protocol ThreadBoardLiveWorkControlling: Sendable {
    func liveWorkTargets(boardID: String, memberIDs: [String]) async throws -> [ThreadBoardLiveWorkTarget]
    func stopLiveWork(_ target: ThreadBoardLiveWorkTarget) async throws
    func forceStopLiveWork(_ target: ThreadBoardLiveWorkTarget) async throws -> ThreadForceStopResponse
}

/// State of Manage live work (RN MobileBoardRescue.tsx).
@Observable
@MainActor
public final class ThreadBoardLiveWorkModel {
    public struct ForceStopRequest: Equatable, Sendable {
        public let target: ThreadBoardLiveWorkTarget
        public let name: String
    }

    public struct Notice: Equatable, Sendable {
        public let title: String
        public let message: String
    }

    public private(set) var isManaging = false
    public private(set) var targets: [String: ThreadBoardLiveWorkTarget] = [:]
    public private(set) var busyMemberIDs: Set<String> = []
    public var pendingForceStop: ForceStopRequest?
    public var notice: Notice?

    @ObservationIgnored private let service: any ThreadBoardLiveWorkControlling
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var reportedLoadFailure = false
    @ObservationIgnored private var boardGeneration: UInt64 = 0

    init(service: any ThreadBoardLiveWorkControlling) {
        self.service = service
    }

    public func toggle() {
        isManaging.toggle()
        generation &+= 1
        reportedLoadFailure = false
        if !isManaging { targets = [:] }
    }

    /// Reads which threads run now. Only the newest read counts. A failed one turns the actions off and is reported once.
    public func refresh(boardID: String, memberIDs: [String]) async {
        guard isManaging else { return }
        generation &+= 1
        let current = generation
        do {
            let loaded = try await service.liveWorkTargets(boardID: boardID, memberIDs: memberIDs)
            guard current == generation else { return }
            let next = Dictionary(loaded.map { ($0.memberID, $0) }, uniquingKeysWith: { first, _ in first })
            if next != targets { targets = next }
            reportedLoadFailure = false
        } catch is CancellationError {
            return
        } catch {
            guard current == generation else { return }
            targets = [:]
            guard !reportedLoadFailure else { return }
            reportedLoadFailure = true
            notice = Notice(title: GoatL10n.sourceText("Couldn't load live work"), message: error.localizedDescription)
        }
    }

    public func stop(memberID: String) async {
        guard let target = targets[memberID], target.canStop else { return }
        await run(target, failure: GoatL10n.sourceText("Couldn't stop the thread")) {
            try await self.service.stopLiveWork(target)
            return nil
        }
    }

    public func requestForceStop(memberID: String, name: String) {
        guard let target = targets[memberID], target.canForceStop else { return }
        pendingForceStop = ForceStopRequest(target: target, name: name)
    }

    /// Stops the run that was on screen when the person asked, even if the list refreshed under the dialog.
    public func confirmForceStop(_ request: ForceStopRequest) async {
        pendingForceStop = nil
        await run(request.target, failure: GoatL10n.sourceText("Couldn't force stop the thread")) {
            let response = try await self.service.forceStopLiveWork(request.target)
            if [response.status, response.outcome].contains("already_stopped") {
                return Notice(title: GoatL10n.sourceText("Nothing to stop"), message: GoatL10n.sourceText("That run had already ended."))
            }
            return ThreadDetailViewModel.forceStopOutcomeAlert(for: response).map {
                Notice(title: $0.title, message: $0.message)
            }
        }
    }

    /// Forgets the board that was shown. Work in flight can no longer change this state.
    func reset() {
        generation &+= 1
        boardGeneration &+= 1
        isManaging = false
        targets = [:]
        busyMemberIDs = []
        pendingForceStop = nil
        notice = nil
        reportedLoadFailure = false
    }

    private func run(
        _ target: ThreadBoardLiveWorkTarget,
        failure: String,
        _ work: () async throws -> Notice?
    ) async {
        guard busyMemberIDs.insert(target.memberID).inserted else { return }
        let board = boardGeneration
        var outcome: Notice?
        do {
            outcome = try await work()
        } catch is CancellationError {
            outcome = nil
        } catch {
            outcome = Notice(title: failure, message: error.localizedDescription)
        }
        guard board == boardGeneration else { return }
        busyMemberIDs.remove(target.memberID)
        if let outcome { notice = outcome }
    }
}

private struct ThreadBoardOpenThreadKey: EnvironmentKey {
    static let defaultValue: (@MainActor (ThreadBoardLiveWorkTarget) -> Void)? = nil
}

extension EnvironmentValues {
    /// Opens a member's thread. The Board sheet sets it when the app can navigate.
    var threadBoardOpenThread: (@MainActor (ThreadBoardLiveWorkTarget) -> Void)? {
        get { self[ThreadBoardOpenThreadKey.self] }
        set { self[ThreadBoardOpenThreadKey.self] = newValue }
    }
}

/// Open thread, Stop and Force stop under one member. An action that cannot run dims in place.
struct ThreadBoardLiveWorkSection: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Environment(\.threadBoardOpenThread) private var openThread
    let member: ThreadBoardMember
    let model: ThreadBoardLiveWorkModel

    var body: some View {
        let target = model.targets[member.id]
        let busy = model.busyMemberIDs.contains(member.id)
        HStack(spacing: 16) {
            action(GoatL10n.sourceText("Open thread", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), enabled: target?.canOpen == true && openThread != nil) {
                if let target { openThread?(target) }
            }
            action(GoatL10n.sourceText("Stop", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), enabled: target?.canStop == true && !busy) {
                Task { await model.stop(memberID: member.id) }
            }
            action(GoatL10n.sourceText("Force stop", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), enabled: target?.canForceStop == true && !busy) {
                model.requestForceStop(memberID: member.id, name: member.displayName)
            }
            Spacer(minLength: 0)
        }
    }

    private func action(_ title: String, enabled: Bool, perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Text(title)
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .goatMinTouchTarget()
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.45)
        .accessibilityLabel("\(title), \(member.displayName)")
    }
}

/// The force stop confirmation and the result notice, shown once per board.
struct ThreadBoardLiveWorkDialogs: ViewModifier {
    @Environment(\.locale) private var locale
    @Bindable var model: ThreadBoardLiveWorkModel

    func body(content: Content) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let name = model.pendingForceStop?.name ?? GoatL10n.sourceText("thread", locale: effectiveLocale)
        content
            .alert(
                GoatL10n.sourceText("Force stop \(name)?", locale: effectiveLocale),
                isPresented: Binding(get: { model.pendingForceStop != nil }, set: { if !$0 { model.pendingForceStop = nil } }),
                presenting: model.pendingForceStop
            ) { request in
                Button(GoatL10n.sourceText("Force stop", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .destructive) { Task { await model.confirmForceStop(request) } }
                Button(GoatL10n.sourceText("Cancel", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .cancel) { }
            } message: { _ in
                Text(GoatL10n.sourceText("This ends the agent process. Work it has not saved is lost.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
            .alert(
                model.notice?.title ?? "",
                isPresented: Binding(get: { model.notice != nil }, set: { if !$0 { model.notice = nil } }),
                presenting: model.notice
            ) { _ in
                Button(GoatL10n.sourceText("OK", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .cancel) { }
            } message: { notice in
                Text(notice.message)
            }
    }
}

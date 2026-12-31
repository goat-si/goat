import SwiftUI

/// Where a step stands that only a person can do.
struct RemoteBrowserStep: Equatable {
    var isOpen = false
    /// The person has taken the step over, nothing is on its way, and the computer can hear that it is done.
    var canFinish = false
}

/// A step to do in the agent's browser tab. The thread's card hands it to the browser view that it opens.
@MainActor @Observable
public final class RemoteBrowserHandoff: Hashable {
    let tabID: String?
    private(set) var isFinishing = false
    var errorMessage: String?
    /// The browser view is on screen, so it shows what goes wrong. The thread is under it.
    @ObservationIgnored var isShown = true
    /// The computer accepted the completion from here. A step that ended in another way leaves the view open.
    private(set) var isDone = false
    @ObservationIgnored private let readStep: @MainActor () -> RemoteBrowserStep
    /// Tells the agent to go on. Returns whether the computer accepted it. It gets this object, so that it does not keep it.
    @ObservationIgnored private let complete: @MainActor (RemoteBrowserHandoff) async -> Bool

    init(
        tabID: String?, step: @escaping @MainActor () -> RemoteBrowserStep,
        complete: @escaping @MainActor (RemoteBrowserHandoff) async -> Bool
    ) {
        self.tabID = tabID
        readStep = step
        self.complete = complete
    }

    var step: RemoteBrowserStep { readStep() }

    /// Gives back control first: the agent cannot use the tab while this phone controls it.
    func finish(in viewModel: RemoteBrowserViewModel) async {
        guard !isFinishing, step.canFinish else { return }
        isFinishing = true
        viewModel.isHandingBack = true
        errorMessage = nil
        defer {
            viewModel.isHandingBack = false
            isFinishing = false
        }
        guard await viewModel.handBackControl() else {
            // The controls above show an error of their own, and nothing reads it out.
            if let message = viewModel.errorMessage {
                AccessibilityNotification.Announcement(message).post()
            } else {
                errorMessage = RemoteBrowserL10n.string(.releaseFailed)
            }
            return
        }
        // Someone can have answered it on another device in the meantime.
        guard step.canFinish else { return }
        isDone = await complete(self)
    }

    nonisolated public static func == (lhs: RemoteBrowserHandoff, rhs: RemoteBrowserHandoff) -> Bool { lhs === rhs }
    nonisolated public func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }
}

extension RemoteBrowserViewModel {
    /// Returns whether this phone holds no control of the thread's pages any more.
    func handBackControl() async -> Bool {
        if isInControl || isControlBusy || activeLease != nil, await !releaseControl() { return false }
        // Takes and releases run in turn, so this comes after those that a change of the tab left behind. Without a tab the
        // computer ends every control of this phone in the thread, also one whose grant never arrived here.
        return await enqueueControl { [self] in
            do {
                _ = try await service.releaseControl(surface: surface, threadId: threadId, tabId: nil)
                pendingReleases.removeAll()
                return true
            } catch {
                recordReleaseFailure(error, tabId: nil)
                errorMessage = Self.message(for: error, fallback: RemoteBrowserL10n.string(.releaseFailed))
                return false
            }
        }
    }
}

/// Under the browser view while a step is open: tells the agent to go on, then leaves.
struct RemoteBrowserHandoffBar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let handoff: RemoteBrowserHandoff
    let viewModel: RemoteBrowserViewModel
    let isShort: Bool
    let hasRoom: Bool
    let onLeave: () -> Void
    /// The person has been on the tab of the step. Another one can come up when it closes, as after a sign-in.
    @State private var wasOnTab = false

    private var showsTab: Bool {
        hasRoom && viewModel.frameImage != nil && viewModel.unavailableReason == nil && (handoff.tabID == nil || viewModel.activeTabId == handoff.tabID)
    }

    var body: some View {
        let step = handoff.step
        VStack(spacing: 8) {
            // It stays also when the step is gone, for one that someone else has answered.
            if let message = handoff.errorMessage {
                Text(message)
                    .font(.caption)
                    .lineLimit(isShort ? 2 : 5)
                    .foregroundStyle(palette.danger.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if step.isOpen {
                GoatPrimaryButton(
                    RemoteBrowserL10n.string(.stepDone, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                    isFullWidth: true, isDisabled: handoff.isFinishing || !step.canFinish || !wasOnTab
                ) {
                    Task { await handoff.finish(in: viewModel) }
                }
                .accessibilityIdentifier("remote-browser-step-done")
            }
        }
        .padding(.horizontal, 12)
        .padding(.bottom, step.isOpen || handoff.errorMessage != nil ? 10 : 0)
        .onChange(of: showsTab, initial: true) { _, isOnTab in
            if isOnTab { wasOnTab = true }
        }
        .onChange(of: handoff.isDone) { _, isDone in
            if isDone { onLeave() }
        }
        .onChange(of: handoff.errorMessage) { _, message in
            if let message { AccessibilityNotification.Announcement(message).post() }
        }
        .onAppear { handoff.isShown = true }
        .onDisappear { handoff.isShown = false }
    }
}

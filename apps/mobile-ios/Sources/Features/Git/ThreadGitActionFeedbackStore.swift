import Foundation
import Observation
import SwiftUI

public struct ThreadGitActionFailureMessage: Sendable, Equatable, Hashable {
    public let title: String
    public let description: String?

    public init(title: String, description: String? = nil) {
        self.title = title
        self.description = description
    }
}

/// Per-thread Git action progress state driving the thread-header toast overlay
/// (RN `useGitActionProgress` in `apps/mobile/src/state/use-vcs-action-state.ts:112-148`,
/// `apps/mobile/src/features/threads/GitActionProgressOverlay.tsx`).
public enum ThreadGitActionProgress: Sendable, Equatable, Hashable {
    case idle
    case running(label: String, startedAt: Date, lastOutputLine: String? = nil)
    case success(title: String, description: String? = nil, prUrl: String? = nil)
    case failure(ThreadGitActionFailureMessage)
}

/// Shared per-thread Git progress & failure notification store
/// (RN `useGitActionProgress` / `useGitActionResultNotification`).
///
/// Ownership contract for UI consumers (e.g. `ThreadDetailView`'s toast overlay):
/// - Read `progress(for: thread)` (or `isRunning(for: thread)`) from `ThreadGitActionFeedbackStore.shared`.
/// - `.success` auto-dismisses back to `.idle` after `successAutoDismissDuration` (default 5 s), owned by this store.
/// - `.failure` persists until `dismiss(for: thread)` is called or a subsequent action starts.
/// - Existing `failure(for:)`, `recordFailure(title:description:for:)`, `dismiss(for:)`, and `clearAll()` APIs
///   remain intact for `ThreadGitActionFailureBanner` in Git sheets and Review.
@MainActor
@Observable
public final class ThreadGitActionFeedbackStore {
    public typealias AutoDismissScheduler =
        @MainActor (Duration, @escaping @MainActor () -> Void) -> @MainActor () -> Void

    public static var defaultFailureTitle: String { GitL10n.gitActionFailed() }
    public static let defaultSuccessAutoDismissDuration: Duration = .seconds(5)
    public static let shared = ThreadGitActionFeedbackStore()

    private var failuresByThread: [GoatThreadRef: ThreadGitActionFailureMessage] = [:]
    private var progressByThread: [GoatThreadRef: ThreadGitActionProgress] = [:]
    private var statusRevisionByThread: [GoatThreadRef: UInt64] = [:]

    /// What somebody typed for a pull request that is not created yet, so a failure does not lose it.
    @ObservationIgnored var pullRequestDrafts: [GoatThreadRef: (branch: String?, draft: ThreadGitPullRequestDraft)] = [:]

    @ObservationIgnored private var nextTokenCounter: UInt64 = 0
    @ObservationIgnored private var generationByThread: [GoatThreadRef: UInt64] = [:]
    @ObservationIgnored private var activePhaseByThread: [GoatThreadRef: (label: String, startedAt: Date)] = [:]
    @ObservationIgnored private var cancelAutoDismissByThread: [GoatThreadRef: @MainActor () -> Void] = [:]
    @ObservationIgnored private let successAutoDismissDuration: Duration
    @ObservationIgnored private let autoDismissScheduler: AutoDismissScheduler

    public convenience init() {
        self.init(successAutoDismissDuration: Self.defaultSuccessAutoDismissDuration, autoDismissScheduler: nil)
    }

    public init(
        successAutoDismissDuration: Duration = defaultSuccessAutoDismissDuration,
        autoDismissScheduler: AutoDismissScheduler? = nil
    ) {
        self.successAutoDismissDuration = successAutoDismissDuration
        self.autoDismissScheduler = autoDismissScheduler ?? Self.defaultAutoDismissScheduler
    }

    // MARK: - Reading

    public func progress(for thread: GoatThreadRef) -> ThreadGitActionProgress {
        progressByThread[thread] ?? .idle
    }

    public func isRunning(for thread: GoatThreadRef) -> Bool {
        if case .running = progressByThread[thread] {
            return true
        }
        return false
    }

    public func failure(for thread: GoatThreadRef) -> ThreadGitActionFailureMessage? {
        failuresByThread[thread]
    }

    /// Monotonic counter incremented whenever a Git mutation succeeds for `thread`, so observers like
    /// `ThreadDetailView` can reload `ThreadChromeViewModel` and keep the header Git menu fresh.
    public func statusRevision(for thread: GoatThreadRef) -> UInt64 {
        statusRevisionByThread[thread] ?? 0
    }

    /// Marks `thread`'s Git status as changed (called automatically by `recordSuccess`, and by branch/worktree mutations).
    public func recordStatusChange(for thread: GoatThreadRef) {
        let next = (statusRevisionByThread[thread] ?? 0) &+ 1
        statusRevisionByThread[thread] = next == 0 ? 1 : next
    }

    // MARK: - State Transitions

    /// Starts a running action for `thread`, clearing any prior failure or pending success auto-dismiss,
    /// and returns a monotonic `actionToken` so late completions from superseded actions are ignored.
    @discardableResult
    public func beginRunning(
        label: String,
        startedAt: Date = Date(),
        lastOutputLine: String? = nil,
        for thread: GoatThreadRef
    ) -> UInt64 {
        cancelAutoDismiss(for: thread)
        activePhaseByThread.removeValue(forKey: thread)
        failuresByThread.removeValue(forKey: thread)
        let token = nextGeneration(for: thread)
        activePhaseByThread[thread] = (label: label, startedAt: startedAt)
        progressByThread[thread] = .running(
            label: label,
            startedAt: startedAt,
            lastOutputLine: lastOutputLine
        )
        return token
    }

    /// Applies a streaming phase or hook event from an in-flight stacked Git action
    /// (RN `packages/client-runtime/src/state/vcsAction.ts:344-394`, P11O-02).
    public func applyProgressEvent(
        _ event: ThreadGitActionProgressEvent,
        at now: Date = Date(),
        for thread: GoatThreadRef,
        actionToken: UInt64? = nil
    ) {
        guard isCurrentToken(actionToken, for: thread) else { return }
        guard case .running(let currentLabel, let currentStartedAt, _) = progressByThread[thread] else { return }
        switch event {
        case .phaseStarted(let label):
            activePhaseByThread[thread] = (label: label, startedAt: now)
            progressByThread[thread] = .running(label: label, startedAt: now, lastOutputLine: nil)
        case .hookStarted(let hookName):
            if activePhaseByThread[thread] == nil {
                activePhaseByThread[thread] = (label: currentLabel, startedAt: currentStartedAt)
            }
            progressByThread[thread] = .running(
                label: GitL10n.runningHook(hookName),
                startedAt: now,
                lastOutputLine: nil
            )
        case .hookOutput(let text):
            updateRunningOutput(text, for: thread, actionToken: actionToken)
        case .hookFinished:
            let phase = activePhaseByThread[thread] ?? (label: currentLabel, startedAt: currentStartedAt)
            progressByThread[thread] = .running(
                label: phase.label,
                startedAt: phase.startedAt,
                lastOutputLine: nil
            )
        }
    }

    public func updateRunningOutput(
        _ lastOutputLine: String?,
        for thread: GoatThreadRef,
        actionToken: UInt64? = nil
    ) {
        guard isCurrentToken(actionToken, for: thread) else { return }
        guard case .running(let label, let startedAt, _) = progressByThread[thread] else { return }
        progressByThread[thread] = .running(
            label: label,
            startedAt: startedAt,
            lastOutputLine: lastOutputLine
        )
    }

    /// Records a finished success toast for `thread` and schedules auto-dismiss after `successAutoDismissDuration` (5 s).
    public func recordSuccess(
        title: String,
        description: String? = nil,
        prUrl: String? = nil,
        for thread: GoatThreadRef,
        actionToken: UInt64? = nil
    ) {
        guard isCurrentToken(actionToken, for: thread) else { return }
        cancelAutoDismiss(for: thread)
        activePhaseByThread.removeValue(forKey: thread)
        failuresByThread.removeValue(forKey: thread)
        let successGeneration = nextGeneration(for: thread)
        recordStatusChange(for: thread)
        progressByThread[thread] = .success(title: title, description: description, prUrl: prUrl)

        guard successAutoDismissDuration > .zero else { return }
        cancelAutoDismissByThread[thread] = autoDismissScheduler(successAutoDismissDuration) { [weak self] in
            guard let self, self.generationByThread[thread] == successGeneration else { return }
            self.cancelAutoDismissByThread.removeValue(forKey: thread)
            self.progressByThread.removeValue(forKey: thread)
        }
    }

    public func recordFailure(title: String, description: String?, for thread: GoatThreadRef) {
        recordFailure(title: title, description: description, for: thread, actionToken: nil)
    }

    public func recordFailure(
        title: String,
        description: String?,
        for thread: GoatThreadRef,
        actionToken: UInt64?
    ) {
        guard isCurrentToken(actionToken, for: thread) else { return }
        cancelAutoDismiss(for: thread)
        activePhaseByThread.removeValue(forKey: thread)
        _ = nextGeneration(for: thread)
        let message = ThreadGitActionFailureMessage(title: title, description: description)
        failuresByThread[thread] = message
        progressByThread[thread] = .failure(message)
    }

    public func dismiss(for thread: GoatThreadRef) {
        cancelAutoDismiss(for: thread)
        activePhaseByThread.removeValue(forKey: thread)
        _ = nextGeneration(for: thread)
        failuresByThread.removeValue(forKey: thread)
        progressByThread.removeValue(forKey: thread)
    }

    /// Dismisses only when `actionToken` still matches the active generation (safe for `CancellationError`).
    public func dismissIfCurrent(for thread: GoatThreadRef, actionToken: UInt64) {
        guard generationByThread[thread] == actionToken else { return }
        dismiss(for: thread)
    }

    public func clearAll() {
        for cancel in cancelAutoDismissByThread.values {
            cancel()
        }
        cancelAutoDismissByThread.removeAll()
        activePhaseByThread.removeAll()
        failuresByThread.removeAll()
        progressByThread.removeAll()
        statusRevisionByThread.removeAll()
        generationByThread.removeAll()
    }

    // MARK: - RN Copy Helpers

    /// Runs a stacked Git action with unified progress, cancellation, and toast handling.
    public func runTrackedAction(
        client: any GoatCoreClientProtocol,
        thread: GoatThreadRef,
        input: ThreadGitActionRequest,
        fallbackSuccessTitle: String = GitL10n.sourceControlUpdated()
    ) async -> ThreadGitActionOutcome? {
        let token = beginRunning(label: Self.runningLabel(for: input.action), for: thread)
        do {
            let outcome = try await client.runThreadGitAction(
                thread: thread,
                input: input,
                onProgress: { [weak self] event in
                    self?.applyProgressEvent(event, for: thread, actionToken: token)
                }
            )
            let title = outcome.summary.trimmingCharacters(in: .whitespacesAndNewlines)
            recordSuccess(
                title: title.isEmpty ? fallbackSuccessTitle : title,
                description: outcome.description,
                prUrl: outcome.prURL,
                for: thread,
                actionToken: token
            )
            return outcome
        } catch is CancellationError {
            dismissIfCurrent(for: thread, actionToken: token)
            return nil
        } catch {
            recordFailure(
                title: Self.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
            return nil
        }
    }

    /// Runs `pullThreadGitBranch` with unified progress, cancellation, and toast handling.
    public func runTrackedPull(
        client: any GoatCoreClientProtocol,
        thread: GoatThreadRef
    ) async -> ThreadGitActionOutcome? {
        let token = beginRunning(label: GitL10n.pullingLatestChanges(), for: thread)
        do {
            let outcome = try await client.pullThreadGitBranch(thread: thread)
            let title = outcome.summary.trimmingCharacters(in: .whitespacesAndNewlines)
            recordSuccess(
                title: title.isEmpty ? GitL10n.pulledLatest() : title,
                description: outcome.description,
                prUrl: outcome.prURL,
                for: thread,
                actionToken: token
            )
            return outcome
        } catch is CancellationError {
            dismissIfCurrent(for: thread, actionToken: token)
            return nil
        } catch {
            recordFailure(
                title: Self.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
            return nil
        }
    }

    public static func runningLabel(
        for action: ThreadGitStackedAction,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        GitL10n.runningLabel(for: action, locale: locale)
    }

    /// Matches RN `formatElapsedSeconds` (`use-vcs-action-state.ts:104-109`): returns `nil` under 2 s,
    /// then `"Running for Ns"`.
    public static func formatElapsedDescription(
        startedAt: Date,
        now: Date = Date(),
        locale: Locale = GoatL10n.activeLocale
    ) -> String? {
        let elapsed = max(0, Int(floor(now.timeIntervalSince(startedAt))))
        guard elapsed >= 2 else { return nil }
        return GitL10n.runningForSeconds(elapsed, locale: locale)
    }

    // MARK: - Private Helpers

    private func nextGeneration(for thread: GoatThreadRef) -> UInt64 {
        nextTokenCounter &+= 1
        if nextTokenCounter == 0 { nextTokenCounter = 1 }
        generationByThread[thread] = nextTokenCounter
        return nextTokenCounter
    }

    private func isCurrentToken(_ token: UInt64?, for thread: GoatThreadRef) -> Bool {
        guard let token else { return true }
        return generationByThread[thread] == token
    }

    private func cancelAutoDismiss(for thread: GoatThreadRef) {
        cancelAutoDismissByThread.removeValue(forKey: thread)?()
    }

    private static let defaultAutoDismissScheduler: AutoDismissScheduler = { duration, fire in
        let task = Task { @MainActor in
            try? await Task.sleep(for: duration)
            guard !Task.isCancelled else { return }
            fire()
        }
        return { task.cancel() }
    }
}

/// RN `GitActionFailure` card (`gitSheetComponents.tsx:28-51`) rendered at the top of Git sheets and Review.
public struct ThreadGitActionFailureBanner: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let thread: GoatThreadRef
    public var store: ThreadGitActionFeedbackStore

    public init(thread: GoatThreadRef, store: ThreadGitActionFeedbackStore = .shared) {
        self.thread = thread
        self.store = store
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if let failure = store.failure(for: thread) {
            VStack(alignment: .leading, spacing: 6) {
                Text(failure.title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.danger.color)
                if let description = failure.description, !description.isEmpty {
                    Text(GitL10n.displayedMessage(description, locale: effectiveLocale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
                // RN `Button tone="text"` is a 48 pt target (gitSheetComponents.tsx:48, P15C-10).
                Button {
                    store.dismiss(for: thread)
                } label: {
                    Text(GitL10n.dismiss(locale: effectiveLocale))
                        .frame(minHeight: 48)
                        .contentShape([.interaction, .accessibility], Rectangle())
                }
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .buttonStyle(.plain)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .accessibilityElement(children: .contain)
        }
    }
}

import Foundation
import Observation
import SwiftUI

/// A search hit waiting for its thread's screen (RN `threadMessageJump.ts`): the screen on that thread takes it,
/// now or once it opens.
@MainActor
@Observable
final class ThreadHistoryJump {
    struct Request: Equatable {
        let id: Int
        let threadKey: String
        let messageID: String
        let query: String
        let at: Date
    }

    static let shared = ThreadHistoryJump()
    /// RN `PENDING_JUMP_MS`: a screen that never opened does not jump minutes later.
    static let lifetime: TimeInterval = 30

    private(set) var pending: Request?
    @ObservationIgnored private var sequence = 0

    func request(threadID: String, messageID: String, query: String, now: Date = Date()) {
        sequence += 1
        pending = Request(id: sequence, threadKey: Self.threadKey(threadID), messageID: messageID, query: query, at: now)
    }

    func take(threadID: String, now: Date = Date()) -> Request? {
        guard let waiting = pending else { return nil }
        guard now.timeIntervalSince(waiting.at) < Self.lifetime else {
            pending = nil
            return nil
        }
        guard waiting.threadKey == Self.threadKey(threadID) else { return nil }
        pending = nil
        return waiting
    }

    /// The thread's own id, whichever host scope or relay prefix it was named with.
    private static func threadKey(_ threadID: String) -> String {
        let scoped = HostScopedThreadID.rawThreadID(from: threadID)
        return HistorySearchWire.decodeRemoteThreadID(scoped)?.rawThreadId ?? scoped
    }
}

/// What a jump reads and drives, so its bounds can be tested without a host.
struct ThreadHistoryJumpSource {
    var isPresent: @MainActor () -> Bool
    /// The thread shows its saved messages and the computer has not answered yet.
    var isOpening: @MainActor () -> Bool = { false }
    var hasMore: @MainActor () -> Bool
    var isBusy: @MainActor () -> Bool
    var loadOlder: @MainActor () async -> Bool
    var errorMessage: @MainActor () -> String?
    var deferredRunIDs: @MainActor () -> [String]
    var loadDeferred: @MainActor (String) async -> Void
}

extension ThreadHistoryJumpSource {
    @MainActor
    init(viewModel: ThreadDetailViewModel, messageID: String) {
        var pageLimit = ThreadHistoryPageMerger.defaultPageLimit
        self.init(
            isPresent: { viewModel.branchVisibleMessages.contains { $0.id == messageID } },
            isOpening: { viewModel.awaitsFirstPage },
            hasMore: { viewModel.hasMoreHistory },
            isBusy: { viewModel.isLoadingOlderHistory },
            loadOlder: {
                let requested = pageLimit
                pageLimit = min(500, pageLimit * 2)
                return await viewModel.loadOlderHistory(limit: requested)
            },
            errorMessage: { viewModel.olderHistoryError },
            deferredRunIDs: {
                var seen = Set<String>()
                return (viewModel.feedDetail?.feed?.entries ?? []).compactMap { entry -> String? in
                    guard case .activity(let activity) = entry, activity.deferredWork,
                          let runID = activity.runID, seen.insert(runID).inserted else { return nil }
                    return runID
                }
            },
            loadDeferred: { _ = await viewModel.loadDeferredTurnWork(runID: $0) }
        )
    }
}

enum ThreadHistoryJumpOutcome: Equatable {
    enum Failure: Equatable { case notInHistory, pageLimit, loadFailed(String), busy }
    case found, cancelled, notFound(Failure)
}

enum ThreadHistoryJumpLoader {
    static let maxPages = 20
    static let maxDeferredRuns = 8
    /// Waits for someone else's page load, 10 s at the default pause.
    private static let maxBusyWaits = 200

    /// Loads older pages, then omitted turn work, until the message is in the feed.
    @MainActor
    static func run(_ source: ThreadHistoryJumpSource, pause: Duration = .milliseconds(50)) async -> ThreadHistoryJumpOutcome {
        var pages = 0
        var busyWaits = 0
        var stalls = 0
        while true {
            if Task.isCancelled { return .cancelled }
            if source.isPresent() { return .found }
            // The message may be newer than the saved ones. This wait ends with the request, which has its own time limit.
            if source.isOpening() {
                try? await Task.sleep(for: pause)
                continue
            }
            if source.isBusy() {
                busyWaits += 1
                guard busyWaits <= maxBusyWaits else { return .notFound(.busy) }
                try? await Task.sleep(for: pause)
                continue
            }
            guard source.hasMore() else { break }
            guard pages < maxPages else { return .notFound(.pageLimit) }
            pages += 1
            let loaded = await source.loadOlder()
            if Task.isCancelled { return .cancelled }
            if !loaded {
                if let message = source.errorMessage() { return .notFound(.loadFailed(message)) }
                // A reload can discard a page once; twice means there is no more to get.
                stalls += 1
                if stalls >= 2 { break }
            }
        }
        for runID in source.deferredRunIDs().prefix(maxDeferredRuns) {
            if Task.isCancelled { return .cancelled }
            if source.isPresent() { return .found }
            await source.loadDeferred(runID)
        }
        if Task.isCancelled { return .cancelled }
        return source.isPresent() ? .found : .notFound(.notInHistory)
    }
}

@MainActor
@Observable
final class ThreadHistoryJumpController {
    enum Phase: Equatable { case idle, loading, failed(String) }

    private(set) var phase = Phase.idle
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var generation: UInt64 = 0

    func start(
        source: ThreadHistoryJumpSource,
        locale: Locale = GoatL10n.activeLocale,
        reveal: @escaping @MainActor () -> Void
    ) {
        task?.cancel()
        generation &+= 1
        let current = generation
        phase = .loading
        task = Task { @MainActor [weak self] in
            let outcome = await ThreadHistoryJumpLoader.run(source)
            guard let self, current == self.generation else { return }
            switch outcome {
            case .found:
                self.phase = .idle
                reveal()
            case .cancelled:
                self.phase = .idle
            case .notFound(let failure):
                self.phase = .failed(Self.message(failure, locale: locale))
            }
        }
    }

    func cancel() {
        generation &+= 1
        task?.cancel()
        phase = .idle
    }

    func waitForCompletion() async {
        await task?.value
    }

    private static func message(_ failure: ThreadHistoryJumpOutcome.Failure, locale: Locale) -> String {
        switch failure {
        case .notInHistory:
            return GoatL10n.sourceText(
                "Couldn't reach that message. It may be older than the history this phone holds, or on another branch.", locale: locale
            )
        case .pageLimit:
            return GoatL10n.sourceText("Couldn't reach that message within \(ThreadHistoryJumpLoader.maxPages) earlier pages.", locale: locale)
        case .loadFailed(let detail):
            return GoatL10n.sourceText("Couldn't load earlier messages. \(detail)", locale: locale)
        case .busy:
            return GoatL10n.sourceText("Earlier messages are still loading. Try again.", locale: locale)
        }
    }
}

/// Serves a pending hit on the screen of its thread: opens Find on it, loads until it is there, scrolls to it, and
/// shows progress with Cancel or the failure with Retry.
struct ThreadHistoryJumpModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: ThreadDetailViewModel
    let chrome: ThreadChromeViewModel
    @Binding var scrolledMessageID: String?
    /// The find bar's height, which the status sits below.
    let findBarHeight: CGFloat
    var jump = ThreadHistoryJump.shared
    @State private var controller = ThreadHistoryJumpController()
    @State private var lastRequest: ThreadHistoryJump.Request?
    @State private var isVisible = false

    private var isLoaded: Bool {
        if case .loaded = viewModel.loadState { return true }
        return false
    }

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .top) { status }
            .onAppear {
                isVisible = true
                serve()
            }
            .onDisappear {
                isVisible = false
                controller.cancel()
            }
            .onChange(of: jump.pending?.id) { _, _ in serve() }
            .onChange(of: isLoaded) { _, _ in serve() }
            .onChange(of: viewModel.threadID) { _, _ in
                controller.cancel()
                lastRequest = nil
                serve()
            }
    }

    private func serve() {
        guard isVisible, isLoaded, let request = jump.take(threadID: viewModel.threadID) else { return }
        lastRequest = request
        run(request)
    }

    private func run(_ request: ThreadHistoryJump.Request) {
        chrome.openFind(messages: viewModel.branchVisibleMessages)
        chrome.findViewModel?.open(initialQuery: request.query, startEntryID: request.messageID)
        controller.start(
            source: ThreadHistoryJumpSource(viewModel: viewModel, messageID: request.messageID), locale: locale
        ) {
            let reveals = viewModel.scrollState.findReveals
            Task { @MainActor in
                // The feed lays out a screen or page it just got before it can scroll to a row in it.
                try? await Task.sleep(for: .milliseconds(300))
                // Another match was picked meanwhile, the reader moves the feed, or the screen is gone.
                guard isVisible, reveals == viewModel.scrollState.findReveals, !viewModel.scrollState.isUserDragging else { return }
                let match = chrome.findViewModel?.activeMatch
                scrolledMessageID = request.messageID
                viewModel.markFindReveal(match?.entryId == request.messageID ? match : nil)
            }
        }
    }

    @ViewBuilder
    private var status: some View {
        switch controller.phase {
        case .idle:
            EmptyView()
        case .loading:
            card {
                ProgressView().controlSize(.small)
                label(GoatL10n.sourceText("Finding the message…", locale: locale))
                action(GoatL10n.sourceText("Cancel", locale: locale)) { controller.cancel() }
            }
        case .failed(let message):
            card {
                label(message)
                if let lastRequest {
                    action(GoatL10n.sourceText("Retry", locale: locale)) { run(lastRequest) }
                }
                Button {
                    controller.cancel()
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Dismiss", locale: locale))
            }
        }
    }

    private func card(@ViewBuilder _ content: () -> some View) -> some View {
        let shape = RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
        return HStack(spacing: 8, content: content)
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .background(palette.recessedTray.color, in: shape)
            .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
            .threadFeedTapExcluded()
            .padding(.horizontal, 12)
            .padding(.top, (chrome.findViewModel == nil ? 0 : findBarHeight) + 8)
    }

    private func label(_ text: String) -> some View {
        Text(text)
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.foreground.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 8)
    }

    private func action(_ title: String, perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Text(title)
                .font(GoatTokens.Typography.caption.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

import SwiftUI

/// RN `ThreadFeedPlaceholder` (`apps/mobile/src/features/threads/ThreadFeedPlaceholder.tsx:13-67`): the feed area's
/// centered message, a bold title over a secondary line, at most 320 points wide, with a spinner while loading
/// or a recessed monochrome Retry action when an uncached thread is opened offline (Board seq 920 P0).
struct ThreadFeedPlaceholderView: View {
    enum LoadedPlaceholderKind: Sendable, Equatable {
        case empty
        case offlineUncached
    }

    struct LoadedPlaceholder: Sendable, Equatable {
        let kind: LoadedPlaceholderKind
        let title: String
        let detail: String
        var showsRetry: Bool { kind == .offlineUncached }
    }

    @Environment(\.goatPalette) private var palette
    let title: String
    let detail: String
    var loading = false
    var icon: String? = nil
    var retryLabel: String? = nil
    var onRetry: (() -> Void)? = nil

    /// RN `ThreadFeed.tsx:965-984`: a ready thread with nothing in it and no work running.
    static let empty = (title: "No conversation yet", detail: "Ask the agent to inspect the repo, run a command, or continue the active thread.")
    /// RN `ThreadFeed.tsx:737-753`: the thread is still loading and nothing is shown yet.
    static let syncing = (title: "Syncing conversation…", detail: "Loading recent messages from the host.")

    static func retryLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.isKoreanLocale(locale) ? "다시 시도" : "Retry"
    }

    static func offlineUncached(
        machineName: String?,
        locale: Locale = GoatL10n.activeLocale
    ) -> LoadedPlaceholder {
        let trimmedMachine = machineName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let isKo = GoatL10n.isKoreanLocale(locale)
        let title = isKo ? "호스트 오프라인" : "Host offline"
        let detail: String
        if isKo {
            detail = trimmedMachine.isEmpty
                ? "호스트에 연결되어 있지 않아 아직 기기에 캐시되지 않은 대화를 불러올 수 없습니다. 연결이 복구되면 자동으로 새로고침됩니다."
                : "\(trimmedMachine)에 연결되어 있지 않아 아직 기기에 캐시되지 않은 대화를 불러올 수 없습니다. 연결이 복구되면 자동으로 새로고침됩니다."
        } else {
            detail = trimmedMachine.isEmpty
                ? "This conversation isn't cached on this device while the host is offline. It reloads automatically when reconnected."
                : "This conversation isn't cached on this device while \(trimmedMachine) is offline. It reloads automatically when reconnected."
        }
        return LoadedPlaceholder(kind: .offlineUncached, title: title, detail: detail)
    }

    /// True when a thread snapshot has no locally cached conversation content AND its host is disconnected.
    /// Distinguished from a genuinely empty connected thread even if summary status reports Working (`isStreamingActive`).
    static func isOfflineUncached(_ detail: ThreadDetailSnapshot) -> Bool {
        let isDisconnected = detail.isMachineOffline || detail.connection.phase != .connected
        guard isDisconnected else { return false }
        let source = ThreadFeedSourceResolver.resolve(
            feed: detail.feed, messages: detail.messages, isStreamingActive: detail.isStreamingActive
        ).source
        let hasCachedContent = !detail.messages.isEmpty
            || !source.entries.isEmpty
            || !detail.outboxEntries.isEmpty
            || source.activeWorkStartedAt != nil
        return !hasCachedContent
    }

    /// The placeholder a loaded thread shows instead of the feed, or nil when the feed has something to show.
    /// RN tests the presented feed, not the messages (ThreadFeed.tsx:965-969), so work or retained entries keep it hidden.
    /// Offline & uncached threads take precedence so Working threads never render blank and Settled threads never claim empty.
    static func loadedContent(
        for detail: ThreadDetailSnapshot,
        locale: Locale = GoatL10n.activeLocale
    ) -> LoadedPlaceholder? {
        if isOfflineUncached(detail) {
            return offlineUncached(machineName: detail.summary.machineName, locale: locale)
        }
        guard !detail.isStreamingActive else { return nil }
        let source = ThreadFeedSourceResolver.resolve(
            feed: detail.feed, messages: detail.messages, isStreamingActive: detail.isStreamingActive
        ).source
        guard source.entries.isEmpty && source.activeWorkStartedAt == nil && !source.runlessWorkActive else {
            return nil
        }
        return LoadedPlaceholder(kind: .empty, title: empty.title, detail: empty.detail)
    }

    var body: some View {
        VStack(spacing: 10) {
            if loading {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel(title)
                    .padding(.bottom, 2)
            } else if let icon {
                Image(systemName: icon)
                    .font(.system(size: 24, weight: .medium))
                    .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                    .accessibilityHidden(true)
                    .padding(.bottom, 2)
            }
            Text(title)
                .font(.title3.weight(.bold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(detail)
                .font(.subheadline)
                .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                .multilineTextAlignment(.center)
            if let onRetry {
                let buttonTitle = retryLabel ?? Self.retryLabel()
                Button(action: onRetry) {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 13, weight: .semibold))
                        Text(buttonTitle)
                            .font(.system(size: 14, weight: .semibold))
                    }
                    .foregroundStyle(palette.screen.color)
                    .padding(.horizontal, 18)
                    .frame(minHeight: 40)
                    .background(Capsule().fill(palette.foreground.color))
                }
                .buttonStyle(.plain)
                .padding(.top, 6)
                .accessibilityLabel(buttonTitle)
            }
        }
        .frame(maxWidth: 320)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding + 24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

import SwiftUI

extension GoatBotFullViewModel {
    var contentState: GoatBotChatContentState {
        guard rows.isEmpty else { return isShowingSavedMessages ? .saved : .live }
        // The person asked again, so the failure from before is over. A chat that loaded without a message stays as it is.
        if link.isAsked, loadPhase != .loaded { return .skeleton }
        switch loadPhase {
        case .idle, .loading: return .skeleton
        case .failed(let message): return .coldFailure(link.coldFailure ?? ThreadOpenFailure(kind: .hostError, details: message))
        case .loaded: return isShowingSavedMessages ? .saved : .live
        }
    }

    func linkCopy(_ locale: Locale) -> ThreadOpenCopy { ThreadOpenCopy(machine: bot?.machineName, locale: locale) }

    /// For the screen of the chat, which reads its rows anyway.
    func linkPresentation(locale: Locale) -> GoatBotChatLinkPresentation {
        GoatBotChatLinkPresentation(
            content: contentState, link: link.shown, isAsked: link.isAsked, hasMessages: !rows.isEmpty, isExplained: visibleFailover != nil,
            copy: linkCopy(locale)
        )
    }

    /// Reads no rows: the header must not be drawn again with every piece of a reply.
    func linkSubtitle(locale: Locale) -> String? {
        guard link.isProlonged else { return nil }
        return GoatBotChatLinkPresentation.subtitle(link.shown, isExplained: visibleFailover != nil, copy: linkCopy(locale))
    }

    /// The banner without the words of an outage, which the strip names. A try that fails after the outage is said anew.
    var visibleBanner: String? {
        guard let banner, banner != link.outageBanner else { return nil }
        return banner
    }
}

/// The bot's name in the header, with the connection under it while a trouble lasts.
struct GoatBotHeaderName: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel

    var body: some View {
        let subtitle = viewModel.linkSubtitle(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        VStack(alignment: .leading, spacing: 0) {
            Text(viewModel.bot?.name ?? "")
                .font(subtitle == nil ? .headline : .subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            if let subtitle {
                Text(subtitle)
                    .font(.caption2)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
        }
    }
}

/// The connection above the composer.
struct GoatBotLinkStrip: View {
    let status: MobileLinkStatus
    let viewModel: GoatBotFullViewModel

    var body: some View {
        MobileLinkStatusStrip(status: status) { viewModel.reconnect() }
            .padding(.horizontal, GoatBotFullMetrics.feedGutter)
            .padding(.vertical, 4)
    }
}

/// A chat without a message to show: the shapes of one that loads, or why it did not.
struct GoatBotColdChatView: View {
    let content: GoatBotChatContentState
    let caption: String?
    let viewModel: GoatBotFullViewModel
    let locale: Locale
    var isStatic = false

    var body: some View {
        let copy = viewModel.linkCopy(locale)
        if case .coldFailure(let failure) = content {
            ThreadOpenFailureView(failure: Self.words(failure, link: viewModel.link.shown, copy: copy), copy: copy) { viewModel.reconnect() }
        } else {
            ThreadOpenSkeletonView(
                caption: caption, label: copy.loading, isImmediate: isStatic || viewModel.link.isAsked || viewModel.link.coldFailure != nil
            )
        }
    }

    static func words(_ failure: ThreadOpenFailure, link: GoatBotChatLinkState, copy: ThreadOpenCopy) -> ThreadOpenPresentation.Failure {
        let isAway = link == .phoneOffline || link == .unreachable || [.offline, .unreachable].contains(failure.kind)
        // An answer of the computer comes with its own words, already in the app's language.
        let message = isAway ? copy.failureMessage(.offline) : failure.kind == .hostError ? failure.details : copy.failureMessage(failure.kind)
        let needsSignIn = !isAway && failure.kind == .signInRequired
        return .init(
            symbolName: isAway ? "wifi.slash" : failure.kind == .slow ? "wifi.exclamationmark"
                : needsSignIn ? "person.crop.circle.badge.exclamationmark" : "exclamationmark.triangle",
            title: copy.failureTitle, message: message.isEmpty ? copy.failureMessage(failure.kind) : message, needsSignIn: needsSignIn,
            details: failure.kind == .hostError ? "" : failure.details
        )
    }
}

/// Follows the connection while the chat is on screen and speaks its changes.
struct GoatBotChatLinkEffects: ViewModifier {
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    let viewModel: GoatBotFullViewModel
    let isLive: Bool
    @State private var announcer = GoatBotLinkAnnouncer()

    private struct Spoken: Equatable {
        let shown: GoatBotChatLinkState
        let epoch: Int
    }

    func body(content: Content) -> some View {
        content
            .task(id: scenePhase == .background) {
                guard isLive, scenePhase != .background else { return }
                viewModel.link.noteWake()
                // Reading the facts costs next to nothing, and the screen changes only with them.
                while !Task.isCancelled {
                    viewModel.syncLink()
                    try? await Task.sleep(for: .seconds(1))
                }
            }
            .onChange(of: Spoken(shown: viewModel.link.shown, epoch: viewModel.link.epoch)) { old, new in
                guard isLive else { return }
                if old.epoch != new.epoch { announcer = GoatBotLinkAnnouncer() }
                let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                let title = viewModel.linkPresentation(locale: effectiveLocale).strip?.title
                if let message = announcer.next(new.shown, title: title, copy: viewModel.linkCopy(effectiveLocale)) {
                    AccessibilityNotification.Announcement(message).post()
                }
            }
    }
}

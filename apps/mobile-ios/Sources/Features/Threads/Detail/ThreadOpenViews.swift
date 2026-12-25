import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The shape of a conversation while its first messages load: a message and its reply, twice, above the composer. It does not
/// move, and it waits a moment, so a thread that opens quickly never flashes it.
struct ThreadOpenSkeletonView: View {
    static let canvasDelay: Duration = .milliseconds(150)

    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let caption: String?
    let label: String
    @State private var isVisible: Bool

    init(caption: String?, label: String, isImmediate: Bool = false) {
        self.caption = caption
        self.label = label
        _isVisible = State(initialValue: isImmediate)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            Spacer(minLength: 0)
            exchange(bubble: 208, replies: [1, 0.86, 0.52])
            exchange(bubble: 148, replies: [0.94, 1, 0.38])
            if let caption {
                Text(caption)
                    .goatFont(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
            }
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
        .opacity(isVisible ? 1 : 0)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(caption ?? label)
        .task {
            guard !isVisible else { return }
            try? await Task.sleep(for: Self.canvasDelay)
            guard !Task.isCancelled else { return }
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.15)) { isVisible = true }
        }
    }

    private func exchange(bubble: CGFloat, replies: [CGFloat]) -> some View {
        VStack(alignment: .leading, spacing: 20) {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(ThreadRNFeedStyle.userBubble(for: palette).color)
                .frame(width: bubble, height: 40)
                .frame(maxWidth: .infinity, alignment: .trailing)
            VStack(alignment: .leading, spacing: 10) {
                ForEach(replies.indices, id: \.self) { index in
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .fill(palette.groupedCard.color)
                        .frame(height: 12)
                        .containerRelativeFrame(.horizontal, alignment: .leading) { width, _ in max(0, width - 32) * replies[index] }
                }
            }
        }
    }
}

/// Why no messages could be shown, with Retry and the technical details to copy.
struct ThreadOpenFailureView: View {
    let failure: ThreadOpenPresentation.Failure
    let copy: ThreadOpenCopy
    let onRetry: () -> Void
    @AccessibilityFocusState private var isFocused: Bool

    var body: some View {
        GoatErrorStateView(
            symbolName: failure.symbolName,
            title: failure.title,
            message: failure.message,
            retryTitle: copy.retry,
            onRetry: onRetry,
            secondaryTitle: failure.details.isEmpty ? nil : copy.copyDetails,
            onSecondary: failure.details.isEmpty ? nil : { Self.copyText(failure.details) },
            needsSignIn: failure.needsSignIn,
            retryAccessibilityLabel: copy.retryLabel
        )
        .accessibilityFocused($isFocused)
        .onAppear { isFocused = true }
    }

    private static func copyText(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
    }
}

/// Says why the requests below cannot be answered yet.
struct ThreadRequestCheckNotice: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: ThreadDetailViewModel

    var body: some View {
        if !viewModel.opening.requestsConfirmed, viewModel.opening.isRequesting, ThreadOpenFacts.hasOpenRequest(in: viewModel.messages) {
            Text(ThreadOpenCopy(machine: nil, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)).checkingRequest)
                .goatFont(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 22)
                .padding(.bottom, 6)
        }
    }
}

/// Follows the thread's socket and speaks changes of its connection while the screen is shown.
struct ThreadOpenEffects: ViewModifier {
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    let viewModel: ThreadDetailViewModel
    @State private var announcer = ThreadOpenAnnouncer()
    @State private var isShown = false

    private struct Spoken: Equatable {
        let content: ThreadContentState
        let link: ThreadLinkState
    }

    func body(content: Content) -> some View {
        content
            .environment(\.threadOutboxLine, viewModel.outboxLine)
            .onAppear {
                isShown = true
                viewModel.opening.slowRetry.setVisible(scenePhase != .background)
            }
            .onDisappear {
                isShown = false
                viewModel.opening.slowRetry.setVisible(false)
            }
            .onChange(of: scenePhase) { _, phase in viewModel.opening.slowRetry.setVisible(isShown && phase != .background) }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
                viewModel.syncSocketStatus()
            }
            .onChange(of: Spoken(content: viewModel.contentState, link: viewModel.linkState), initial: true) { _, state in
                let copy = ThreadOpenCopy(
                    machine: viewModel.openMachineName, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                )
                if let message = announcer.next(content: state.content, link: state.link, copy: copy) {
                    AccessibilityNotification.Announcement(message).post()
                }
            }
    }
}

private struct ThreadOpenModelKey: EnvironmentKey {
    static let defaultValue: ThreadDetailViewModel? = nil
}

extension EnvironmentValues {
    /// The thread whose connection the composer's notice names.
    var threadOpenModel: ThreadDetailViewModel? {
        get { self[ThreadOpenModelKey.self] }
        set { self[ThreadOpenModelKey.self] = newValue }
    }
}

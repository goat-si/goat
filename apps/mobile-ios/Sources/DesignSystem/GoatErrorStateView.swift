import SwiftUI

/// Recoverable error state with explicit Retry and optional secondary action. Its symbol is neutral ink; only a sign-in the
/// person has to do themselves uses the danger ink.
public struct GoatErrorStateView: View {
    @Environment(\.goatPalette) private var palette
    public let symbolName: String
    public let title: String
    public let message: String
    public let retryTitle: String
    public let onRetry: () -> Void
    public let secondaryTitle: String?
    public let onSecondary: (() -> Void)?
    public let needsSignIn: Bool
    public let retryAccessibilityLabel: String?

    public init(
        symbolName: String = "exclamationmark.triangle",
        title: String,
        message: String,
        retryTitle: String = GoatL10n.string(.actionRetry),
        onRetry: @escaping () -> Void,
        secondaryTitle: String? = nil,
        onSecondary: (() -> Void)? = nil,
        needsSignIn: Bool = false,
        retryAccessibilityLabel: String? = nil
    ) {
        self.symbolName = symbolName
        self.title = title
        self.message = message
        self.retryTitle = retryTitle
        self.onRetry = onRetry
        self.secondaryTitle = secondaryTitle
        self.onSecondary = onSecondary
        self.needsSignIn = needsSignIn
        self.retryAccessibilityLabel = retryAccessibilityLabel
    }

    public var body: some View {
        // Scrolls only at text sizes that do not fit.
        ViewThatFits(in: .vertical) {
            content
            ScrollView { content }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var content: some View {
        VStack(spacing: 12) {
            Image(systemName: symbolName)
                .font(.system(size: 26, weight: .medium))
                .foregroundStyle(needsSignIn ? palette.danger.color : palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(title)
                .goatFont(.rowTitle)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(message)
                .goatFont(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 310)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { buttons }
                VStack(spacing: 10) { buttons }
            }
        }
        .padding(24)
    }

    @ViewBuilder
    private var buttons: some View {
        GoatPrimaryButton(retryTitle, action: onRetry)
            .accessibilityLabel(retryAccessibilityLabel ?? retryTitle)
        if let secondaryTitle, let onSecondary {
            GoatSecondaryButton(secondaryTitle, action: onSecondary)
        }
    }
}

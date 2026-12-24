import SwiftUI

/// A failure the draft cannot hide (a draft that was not saved, projects that did not load), with Retry.
struct NewTaskDraftRetryBanner: View {
    @Environment(\.goatPalette) private var palette
    let message: String
    let onRetry: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "exclamationmark.triangle")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.danger.color)
                .accessibilityHidden(true)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(GoatL10n.sourceText("Retry"), action: onRetry)
                .font(GoatTokens.Typography.caption.weight(.semibold))
                .foregroundStyle(palette.focus.color)
                .frame(minWidth: 44, minHeight: 44)
        }
        .padding(.horizontal, 12)
        .accessibilityElement(children: .combine)
    }
}

import SwiftUI

/// RN `WorkspaceFilePreviewError.tsx`: a disconnected machine shows the connection notice
/// (`EnvironmentConnectionNotice.tsx`, phase "available", resource "preview"); any other failure shows Preview
/// unavailable with Try again.
struct FilePreviewFailureView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    let failure: FileAssetState.Failure
    /// The machine's name when the screen knows it; RN falls back to "Environment".
    var environmentLabel: String = "Environment"
    var hasExplicitEnvironmentLabel = false
    let onRetry: () -> Void

    private var displayEnvironmentLabel: String {
        hasExplicitEnvironmentLabel ? environmentLabel : GoatL10n.sourceText("Environment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    var body: some View {
        VStack(spacing: 12) {
            if failure == .disconnected {
                Image(systemName: "bolt.horizontal.circle").font(.system(size: 24)).foregroundStyle(palette.foregroundMuted.color)
                Text(GoatL10n.sourceText("\(displayEnvironmentLabel) is disconnected", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).font(.headline).foregroundStyle(palette.foreground.color)
                Text(GoatL10n.sourceText("Reconnect the environment to load the preview.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Button(GoatL10n.sourceText("Retry now", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), action: onRetry).buttonStyle(.bordered)
            } else {
                Text(GoatL10n.sourceText("Preview unavailable", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).font(.headline).foregroundStyle(palette.foreground.color)
                Text(GoatL10n.sourceText("This file may be missing, unsupported, or unavailable on this environment.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Button(GoatL10n.sourceText("Try again", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), action: onRetry).buttonStyle(.bordered)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: 320)
        .padding(.horizontal, 32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

extension FilePreviewFailureView {
    static func localizedMessage(_ message: String, locale: Locale) -> String {
        if message == "Image could not be loaded." {
            return GoatL10n.sourceText("Image could not be loaded.", locale: locale)
        }
        return message
    }
}

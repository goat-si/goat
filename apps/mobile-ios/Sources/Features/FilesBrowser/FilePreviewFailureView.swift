import SwiftUI

/// RN `WorkspaceFilePreviewError.tsx`: a disconnected machine shows the connection notice
/// (`EnvironmentConnectionNotice.tsx`, phase "available", resource "preview"); any other failure shows Preview
/// unavailable with Try again.
struct FilePreviewFailureView: View {
    @Environment(\.goatPalette) private var palette
    let failure: FileAssetState.Failure
    /// The machine's name when the screen knows it; RN falls back to "Environment".
    var environmentLabel: String = "Environment"
    let onRetry: () -> Void

    var body: some View {
        VStack(spacing: 12) {
            if failure == .disconnected {
                Image(systemName: "bolt.horizontal.circle").font(.system(size: 24)).foregroundStyle(palette.foregroundMuted.color)
                Text("\(environmentLabel) is disconnected").font(.headline).foregroundStyle(palette.foreground.color)
                Text("Reconnect the environment to load the preview.")
                    .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Button("Retry now", action: onRetry).buttonStyle(.bordered)
            } else {
                Text("Preview unavailable").font(.headline).foregroundStyle(palette.foreground.color)
                Text("This file may be missing, unsupported, or unavailable on this environment.")
                    .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Button("Try again", action: onRetry).buttonStyle(.bordered)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: 320)
        .padding(.horizontal, 32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

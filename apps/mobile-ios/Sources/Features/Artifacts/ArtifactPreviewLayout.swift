import Foundation

/// How the Artifact screen lays out what it shows.
enum ArtifactPreviewLayout: Equatable {
    /// Version line, versions, pin and the content card, in one scroll view.
    case card
    /// An HTML page over the whole screen, which scrolls itself. Its versions and pins are in the Versions sheet.
    case page

    static func resolve(kind: String, mode: ArtifactViewerMode, showSource: Bool, text: ArtifactViewerModel.TextState) -> Self {
        guard mode == .sandboxedHTML, kind != "svg", !showSource, case .ready(let html, _) = text,
              !LiveHtmlOversizeNotice.isOversized(html, byteLimit: LiveHtmlSecurityPolicy.maxArtifactBytes) else { return .card }
        return .page
    }
}

extension ArtifactViewerModel {
    var previewLayout: ArtifactPreviewLayout {
        .resolve(kind: artifact?.kind ?? "", mode: mode, showSource: showSource, text: text)
    }
}

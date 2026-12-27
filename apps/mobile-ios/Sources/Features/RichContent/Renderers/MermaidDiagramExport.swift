import ImageIO
import SwiftUI

/// RN's diagram tap (`apps/mobile/src/native/MermaidCodeBlock.tsx:153-205`): the rendered diagram is exported as a PNG and
/// opens in the media viewer, titled "Mermaid diagram", shared as "Mermaid diagram.png", with no source to copy.
enum MermaidDiagramExport {
    private static let folderPrefix = "mermaid-diagram-"

    /// Renders `content` at 3x into "Mermaid diagram.png" in a fresh temporary folder and returns its URL, or nil when
    /// rendering fails.
    @MainActor
    static func png<Content: View>(_ content: Content, palette: GoatColorPalette, colorScheme: ColorScheme, width: CGFloat = 800) -> URL? {
        let renderer = ImageRenderer(content: content
            .frame(width: width)
            .padding(16)
            .background(palette.card.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, colorScheme))
        renderer.scale = 3
        guard let image = renderer.cgImage else { return nil }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(folderPrefix + UUID().uuidString, isDirectory: true)
        guard (try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)) != nil else { return nil }
        let url = folder.appendingPathComponent("Mermaid diagram.png")
        guard let destination = CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil) else {
            try? FileManager.default.removeItem(at: folder)
            return nil
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else {
            // A failed write leaves no folder behind.
            try? FileManager.default.removeItem(at: folder)
            return nil
        }
        return url
    }

    /// The viewer item for an exported diagram: a local export, so the menu offers Copy image and Save or share only.
    static func viewerItem(_ url: URL) -> ThreadMediaItem {
        ThreadMediaItem(id: 0, title: GoatL10n.sourceText("Mermaid diagram"), source: .localExport(url), kind: .image)
    }

    /// Removes an export `png` made, with its folder, when the viewer closes; anything else is left alone.
    static func discard(_ url: URL) {
        let folder = url.deletingLastPathComponent()
        guard folder.lastPathComponent.hasPrefix(folderPrefix),
              folder.deletingLastPathComponent().standardizedFileURL == FileManager.default.temporaryDirectory.standardizedFileURL else { return }
        try? FileManager.default.removeItem(at: folder)
    }
}

/// Fullscreen sheet displaying a Pele-rendered or pre-rendered Mermaid SVG via hardened `LiveHtmlWebView`.
/// Dismisses cleanly if `fragment` becomes unavailable while presented.
struct MermaidSVGFullscreenSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    let fragment: String?
    let diagramType: MermaidDiagramType
    let onDismiss: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let title = "Mermaid · \(diagramType.localizedName(locale: effectiveLocale))"

        NavigationStack {
            Group {
                if let fragment {
                    LiveHtmlWebView(
                        fragment: fragment,
                        mode: .svg,
                        chromeStyle: .embedded,
                        title: title,
                        fullscreen: true
                    )
                    .background(palette.screen.color.ignoresSafeArea())
                } else {
                    Color.clear
                        .onAppear { onDismiss() }
                }
            }
            .navigationTitle(title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.sourceText("Done", locale: effectiveLocale)) {
                        onDismiss()
                    }
                    .accessibilityLabel(GoatL10n.sourceText("Close \(title)", locale: effectiveLocale))
                }
            }
        }
        .presentationSizing(.page)
    }
}

/// Observes `LiveHtmlWebViewPoolCoordinator.shared` solely for SVG-backed Mermaid cards so
/// tap-to-expand is disabled at render time (`isEnabled: isActive`) whenever the slot is LRU-evicted,
/// preventing a synchronous tap-up race with `LiveHtmlWebView`'s Restore button.
struct MermaidSVGTapExpandHost<Content: View>: View {
    @ObservedObject private var pool = LiveHtmlWebViewPoolCoordinator.shared
    let slotID: String
    let onExpand: () -> Void
    @ViewBuilder let content: () -> Content

    var body: some View {
        let isActive = MermaidDiagramView.shouldTriggerSVGTapExpand(
            slotID: slotID,
            isSlotActive: pool.isActive(slotID: slotID)
        )
        content()
            .simultaneousGesture(
                TapGesture().onEnded { onExpand() },
                isEnabled: isActive
            )
    }
}

import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Fenced code block (RN `native/CodeBlockFrame.tsx:12-98`, `native/HighlightedCodeBlock.tsx:100-153`): a hairline frame, a
/// header with the language and icon-only wrap and copy buttons over a hairline, and a long-press menu with Copy and
/// Copy as Markdown.
public struct ThreadCodeBlockView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    public let language: String?
    public let code: String
    public let insideBorderedSurface: Bool
    @State private var isWrapped: Bool = false

    public init(language: String?, code: String, insideBorderedSurface: Bool = false) {
        self.language = language
        self.code = code
        self.insideBorderedSurface = insideBorderedSurface
    }

    /// RN `FENCE_DISPLAY_NAMES`, otherwise the fence capitalized (`HighlightedCodeBlock.tsx:19-35`, `:120`).
    public static func displayName(for fence: String?) -> String {
        let names: [String: String] = [
            "cc": "C++", "cpp": "C++", "cxx": "C++", "cs": "C#", "csharp": "C#", "graphql": "GraphQL",
            "objc": "Objective-C", "objectivec": "Objective-C", "php": "PHP", "rb": "Ruby", "scss": "SCSS",
            "sql": "SQL", "toml": "TOML", "xml": "XML",
        ]
        let fence = (fence ?? "").trimmingCharacters(in: .whitespaces).lowercased()
        return names[fence] ?? (fence.prefix(1).uppercased() + fence.dropFirst())
    }

    public var body: some View {
        let ink = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 14) {
                Text(Self.displayName(for: language))
                    .font(ThreadRNFeedStyle.codeHeaderFont)
                    .foregroundStyle(ink)
                    .lineLimit(1)
                Spacer(minLength: 8)
                headerButton(symbol: "text.alignleft", label: isWrapped ? "Disable line wrap" : "Wrap lines", active: isWrapped) {
                    isWrapped.toggle()
                }
                headerButton(symbol: "doc.on.doc", label: "Copy code", active: false) {
                    copy(code)
                }
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 32)
            .overlay(alignment: .bottom) {
                Rectangle().fill(palette.foreground.color.opacity(0.2)).frame(height: GoatTokens.Layout.borderWidth)
            }

            Group {
                if isWrapped || staticRendering {
                    codeText.fixedSize(horizontal: false, vertical: true)
                } else {
                    ScrollView(.horizontal, showsIndicators: false) {
                        codeText.fixedSize(horizontal: true, vertical: true)
                    }
                }
            }
            .contextMenu {
                Button("Copy", systemImage: "doc.on.doc") { copy(code) }
                Button("Copy as Markdown", systemImage: "doc.text") { copy("\u{60}\u{60}\u{60}\(language ?? "")\n\(code)\n\u{60}\u{60}\u{60}") }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(ThreadRNFeedStyle.mdCodeBg(for: palette).color)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(insideBorderedSurface ? Color.clear : ThreadRNFeedStyle.subtleBorder(for: palette).color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var codeText: some View {
        Text(code.isEmpty ? " " : code)
            .font(ThreadRNFeedStyle.codeFont)
            .lineSpacing(ThreadRNFeedStyle.codeLineSpacing)
            .foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(.leading)
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func headerButton(symbol: String, label: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .regular))
                .foregroundStyle(active ? palette.foreground.color : ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                .frame(width: 22, height: 32)
                .contentShape(Rectangle().inset(by: -10))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private func copy(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
        haptics?.selectionTick()
    }
}


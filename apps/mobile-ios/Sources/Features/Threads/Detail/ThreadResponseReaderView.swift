import SwiftUI

/// RN `AssistantReader` (`apps/mobile/src/features/threads/AssistantReader.tsx:25-66`): the whole reply full screen on the
/// sheet surface, a Close button at the top trailing edge, the markdown scrolling with 20pt sides.
struct ThreadResponseReaderView: View {
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    let text: String

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Spacer()
                Button { dismiss() } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 20, weight: .regular))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 48, height: 48)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Close", locale: locale))
                .padding(.trailing, 8)
            }
            if staticRendering {
                // Headless evidence renders draw scroll views empty; lay the reply out inline instead.
                content.frame(maxHeight: .infinity, alignment: .top).clipped()
            } else {
                ScrollView { content }
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
    }

    private var content: some View {
        ThreadMarkdownRendererView(markdown: text)
            .textSelection(.enabled)
            .padding(.horizontal, 20)
            .padding(.bottom, 24)
    }
}

extension View {
    /// Presents the reply reader full screen on iOS and as a sheet elsewhere.
    func threadResponseReader(isPresented: Binding<Bool>, text: String) -> some View {
        #if os(iOS)
        fullScreenCover(isPresented: isPresented) { ThreadResponseReaderView(text: text) }
        #else
        sheet(isPresented: isPresented) { ThreadResponseReaderView(text: text) }
        #endif
    }
}

import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// RN GoatBotMessageActions menu (GoatBotMessageActions.tsx:77-81): Copy, Select text, Share, in this order.
enum GoatBotMessageAction: String, CaseIterable, Sendable {
    case copy
    case selectText
    case share

    var title: String {
        switch self {
        case .copy: "Copy"
        case .selectText: "Select text"
        case .share: "Share"
        }
    }

    var systemImage: String {
        switch self {
        case .copy: "doc.on.doc"
        case .selectText: "character.cursor.ibeam"
        case .share: "square.and.arrow.up"
        }
    }
}

/// The message the Select text sheet shows; nil while it is closed.
@Observable
@MainActor
final class GoatBotSelectTextState {
    var text: String?
    /// The message VoiceOver's Share action shares; the menu's Share is a ShareLink.
    var shareText: String?

    func perform(_ action: GoatBotMessageAction, text message: String) {
        switch action {
        case .copy: GoatBotPasteboard.copy(message)
        case .selectText: text = message
        case .share: shareText = message
        }
    }

    func close() { text = nil }

    func closeShare() { shareText = nil }
}

extension View {
    /// A bubble's long-press menu and VoiceOver actions (Copy, Select text, Share), with the Select text sheet.
    func goatBotMessageActions(_ text: String) -> some View {
        modifier(GoatBotMessageActionsModifier(text: text))
    }
}

private struct GoatBotMessageActionsModifier: ViewModifier {
    let text: String
    @State private var selection = GoatBotSelectTextState()

    func body(content: Content) -> some View {
        content
            .contextMenu {
                Button(GoatBotMessageAction.copy.title, systemImage: GoatBotMessageAction.copy.systemImage) {
                    selection.perform(.copy, text: text)
                }
                Button(GoatBotMessageAction.selectText.title, systemImage: GoatBotMessageAction.selectText.systemImage) {
                    selection.perform(.selectText, text: text)
                }
                ShareLink(GoatBotMessageAction.share.title, item: text)
            }
            .accessibilityAction(named: GoatBotMessageAction.copy.title) { selection.perform(.copy, text: text) }
            .accessibilityAction(named: GoatBotMessageAction.selectText.title) { selection.perform(.selectText, text: text) }
            .accessibilityAction(named: GoatBotMessageAction.share.title) { selection.perform(.share, text: text) }
            .sheet(isPresented: Binding(get: { selection.text != nil }, set: { if !$0 { selection.close() } })) {
                GoatBotSelectTextSheet(text: selection.text ?? "") { selection.close() }
            }
            #if canImport(UIKit)
            .sheet(isPresented: Binding(get: { selection.shareText != nil }, set: { if !$0 { selection.closeShare() } })) {
                GoatBotShareSheet(text: selection.shareText ?? "")
            }
            #endif
    }
}

#if canImport(UIKit)
/// The system share sheet for VoiceOver's Share action (the menu uses ShareLink).
private struct GoatBotShareSheet: UIViewControllerRepresentable {
    let text: String

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: [text], applicationActivities: nil)
    }

    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
#endif

/// RN GoatBotSelectTextSheet (GoatBotMessageActions.tsx:150-200): the whole message in a page sheet of its own, a
/// "Select text" header with Done, and read-only text in which any range can be selected.
struct GoatBotSelectTextSheet: View {
    @Environment(\.goatPalette) private var palette
    let text: String
    let onDone: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(GoatBotMessageAction.selectText.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Done", action: onDone)
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .padding(.horizontal, 16)
            .padding(.top, 8)
            GoatBotSelectableText(text: text, ink: palette.foreground.color)
                .accessibilityLabel("Message text")
        }
        .background(palette.screen.color.ignoresSafeArea())
        .presentationDetents([.large])
    }
}

#if canImport(UIKit)
/// iOS selects a range only in a read-only text view (RN uses a non-editable multiline TextInput for the same reason).
private struct GoatBotSelectableText: UIViewRepresentable {
    let text: String
    let ink: Color

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.isEditable = false
        view.isSelectable = true
        view.isScrollEnabled = true
        view.backgroundColor = .clear
        view.adjustsFontForContentSizeCategory = true
        view.font = UIFont.preferredFont(forTextStyle: .body)
        view.textContainerInset = UIEdgeInsets(top: 8, left: 12, bottom: 24, right: 12)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        view.text = text
        view.textColor = UIColor(ink)
    }
}
#else
private struct GoatBotSelectableText: View {
    let text: String
    let ink: Color

    var body: some View {
        ScrollView {
            Text(text)
                .font(.body)
                .foregroundStyle(ink)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16)
                .padding(.bottom, 24)
        }
    }
}
#endif

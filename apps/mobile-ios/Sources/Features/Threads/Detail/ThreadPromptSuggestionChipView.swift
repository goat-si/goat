import SwiftUI

/// Pure gating logic matching RN `ThreadPromptSuggestionChip.tsx:36`.
public enum ThreadPromptSuggestionChipLogic {
    public static func shouldDisplay(
        hasSuggestion: Bool,
        isIdle: Bool,
        needsYou: Bool,
        isPlanMode: Bool,
        isDraftEmpty: Bool
    ) -> Bool {
        hasSuggestion && isIdle && !needsYou && !isPlanMode && isDraftEmpty
    }
}

/// 32pt neutral next-prompt suggestion pill above the composer (RN `ThreadPromptSuggestionChip.tsx`).
/// Fill-only on tap (never auto-sends); `×` or typing dismisses for the current `sourceRunId`.
struct ThreadPromptSuggestionChipView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    let environmentID: String
    let threadID: String
    let isIdle: Bool
    let needsYou: Bool
    let isPlanMode: Bool
    let isDraftEmpty: Bool
    let store: ThreadPromptSuggestionStore
    let onFill: (String) -> Void

    @State private var suggestion: ThreadPromptSuggestion?

    static let chipHeight: CGFloat = 32

    init(
        environmentID: String,
        threadID: String,
        isIdle: Bool,
        needsYou: Bool,
        isPlanMode: Bool,
        isDraftEmpty: Bool,
        store: ThreadPromptSuggestionStore = .shared,
        onFill: @escaping (String) -> Void
    ) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.isIdle = isIdle
        self.needsYou = needsYou
        self.isPlanMode = isPlanMode
        self.isDraftEmpty = isDraftEmpty
        self.store = store
        self.onFill = onFill
        _suggestion = State(initialValue: store.suggestion(environmentID: environmentID, threadID: threadID))
    }

    private var isVisible: Bool {
        ThreadPromptSuggestionChipLogic.shouldDisplay(
            hasSuggestion: suggestion != nil,
            isIdle: isIdle,
            needsYou: needsYou,
            isPlanMode: isPlanMode,
            isDraftEmpty: isDraftEmpty
        )
    }

    var body: some View {
        Group {
            if isVisible, let suggestion {
                HStack(spacing: 0) {
                    Button {
                        store.dismiss(environmentID: environmentID, threadID: threadID)
                        self.suggestion = nil
                        onFill(suggestion.text)
                    } label: {
                        Text(suggestion.text)
                            .agentText(size: 14, relativeTo: .subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .padding(.leading, 12)
                            .padding(.trailing, 4)
                            .frame(height: Self.chipHeight)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(useAccessibilityLabel(for: suggestion.text))

                    Button {
                        store.dismiss(environmentID: environmentID, threadID: threadID)
                        self.suggestion = nil
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .padding(.leading, 4)
                            .padding(.trailing, 10)
                            .frame(minWidth: 28, minHeight: Self.chipHeight)
                            .contentShape(Rectangle().inset(by: -6))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(dismissAccessibilityLabel)
                }
                .frame(height: Self.chipHeight)
                .background(palette.card.color, in: Capsule())
                .overlay(
                    Capsule()
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .onAppear {
            refreshSuggestion()
        }
        .onChange(of: "\(environmentID)::\(threadID)") { _, _ in
            refreshSuggestion()
        }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatLivePromptSuggestionDidChange)
                .receive(on: DispatchQueue.main)
        ) { note in
            let rawThread = ComposerRemoteThreadIDParser.parse(threadID).rawThreadID
            if let noteThread = note.userInfo?["threadId"] as? String, noteThread != rawThread {
                return
            }
            refreshSuggestion()
        }
    }

    private func refreshSuggestion() {
        let next = store.suggestion(environmentID: environmentID, threadID: threadID)
        if next != suggestion {
            suggestion = next
        }
    }

    private func useAccessibilityLabel(for text: String) -> String {
        GoatL10n.isKoreanLocale(locale) ? "제안 사용: \(text)" : "Use suggestion: \(text)"
    }

    private var dismissAccessibilityLabel: String {
        GoatL10n.isKoreanLocale(locale) ? "제안 닫기" : "Dismiss suggestion"
    }
}

import SwiftUI

/// The short body of a work card: at most five lines and 240 characters (RN `activity.ts` `workToLiveActivity`).
public struct LiveVoiceWorkPreview: Equatable, Sendable {
    public static let maxLines = 5
    public static let maxCharacters = 240

    public let text: String
    public let isTruncated: Bool

    public init?(summary: String?) {
        let full = (summary ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !full.isEmpty else { return nil }
        let lines = full.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        let head = String(lines.prefix(Self.maxLines).joined(separator: "\n").prefix(Self.maxCharacters))
        isTruncated = lines.count > Self.maxLines || head.count < lines.joined(separator: "\n").count
        text = isTruncated ? head.trimmingCharacters(in: .whitespacesAndNewlines) + "…" : head
    }
}

public extension LiveVoiceV2Work {
    /// The thread "Open thread" goes to: the first linked thread, else the thread the work ran on.
    var openableThreadID: String? {
        let linked = links.first { $0.kind == .thread }?.targetRef
        return (linked.flatMap(LiveVoiceV2TargetRefBuilder.threadID(from:)))
            ?? LiveVoiceV2TargetRefBuilder.threadID(from: targetRef)
    }

    /// The host waits for words from the person, or offers a reply.
    var asksForReply: Bool {
        state == .needsInput || actions.contains(.reply)
    }
}

public extension LiveVoiceV2TargetRefBuilder {
    /// The thread in `thread:<id>` or `bot:<id>:thread:<id>`; nil for a bot without a thread.
    static func threadID(from targetRef: String) -> String? {
        let parts = targetRef.split(separator: ":", omittingEmptySubsequences: false).map(String.init)
        let id: String
        switch parts.count {
        case 2 where parts[0] == "thread": id = parts[1]
        case 4 where parts[0] == "bot" && parts[2] == "thread": id = parts[3]
        default: return nil
        }
        return id.isEmpty ? nil : id
    }
}

/// One thing the agent did or asks for during a call (RN `LiveActivityRow.tsx`).
struct LiveVoiceV2WorkCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let work: LiveVoiceV2Work
    let canType: Bool
    let onOpenThread: ((String) -> Void)?
    let onType: () -> Void
    let onDecide: (String, Bool) -> Void

    @State private var showsFullText = false

    private var t: LiveVoiceL10n { LiveVoiceL10n(locale) }
    private var needsYou: Bool { work.state == .needsConfirmation || work.state == .needsInput }

    /// Approving takes the whole request on screen (RN `canApprove`); a cut one is opened with Show all first.
    nonisolated static func canApprove(_ preview: LiveVoiceWorkPreview?, showsFullText: Bool) -> Bool {
        guard let preview else { return false }
        return !preview.isTruncated || showsFullText
    }

    var body: some View {
        let preview = LiveVoiceWorkPreview(summary: work.summary)
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                if needsYou {
                    Circle()
                        .fill(palette.attention.color)
                        .frame(width: GoatTokens.Layout.attentionDotSize, height: GoatTokens.Layout.attentionDotSize)
                        .accessibilityLabel(t("Needs you"))
                }
                Text(work.title)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
            }

            if let preview {
                Text(showsFullText ? (work.summary ?? preview.text) : preview.text)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                if preview.isTruncated {
                    Button(t(showsFullText ? "Show less" : "Show all")) { showsFullText.toggle() }
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.foreground.color)
                        .goatMinTouchTarget()
                        .buttonStyle(.plain)
                        // Keeps the 44pt target without its empty rows above and below the words.
                        .padding(.vertical, -10)
                }
            }

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { actions(preview) }
                VStack(alignment: .leading, spacing: 8) { actions(preview) }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .onChange(of: work.summary) { _, _ in showsFullText = false }
    }

    @ViewBuilder
    private func actions(_ preview: LiveVoiceWorkPreview?) -> some View {
        if work.state == .needsConfirmation, let requestID = work.requestID {
            cardButton("Approve", isPrimary: true, isEnabled: Self.canApprove(preview, showsFullText: showsFullText)) {
                onDecide(requestID, true)
            }
            cardButton("Decline") { onDecide(requestID, false) }
        }
        if work.asksForReply {
            cardButton("Type", isEnabled: canType, action: onType)
                .accessibilityLabel(t.replyAbout(work.title))
        }
        if let onOpenThread, let threadID = work.openableThreadID {
            cardButton("Open thread") { onOpenThread(threadID) }
                .accessibilityHint(t("Keeps the call running"))
        }
    }

    private func cardButton(
        _ title: String,
        isPrimary: Bool = false,
        isEnabled: Bool = true,
        action: @escaping () -> Void
    ) -> some View {
        let style = ComposerCapsuleStyle.resolved(for: palette)
        let fill = isEnabled ? (isPrimary ? palette.primary : palette.groupedCard) : style.sendDisabledBackground
        let ink = isEnabled ? (isPrimary ? palette.primaryForeground : palette.foreground) : style.sendDisabledForeground
        return Button(action: action) {
            Text(t(title))
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(ink.color)
                .lineLimit(1)
                .padding(.horizontal, 14)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(fill.color, in: Capsule())
        }
        .buttonStyle(.plain)
        .disabled(!isEnabled)
    }
}

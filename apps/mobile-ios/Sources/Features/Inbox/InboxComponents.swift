import SwiftUI

public struct InboxBucketSectionHeader: View {
    @Environment(\.goatPalette) private var palette
    public let bucket: InboxPriorityBucket
    public let count: Int

    public init(bucket: InboxPriorityBucket, count: Int) {
        self.bucket = bucket
        self.count = count
    }

    public var body: some View {
        let presentation = InboxBucketHeaderPresentation.presentation(for: bucket)
        HStack(spacing: 8) {
            if presentation.showsDot {
                Circle()
                    .fill(dotColor(for: presentation.tone))
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)
            }
            Text(bucket.rawValue)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
            Rectangle()
                .fill(palette.border.color)
                .frame(height: 1)
            Text("\(count)")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(
                    presentation.tone == .attention
                        ? palette.attention.color
                        : palette.foregroundMuted.color
                )
                .goatTabularDigits()
        }
        .padding(.horizontal, 4)
        .padding(.top, 2)
    }

    private func dotColor(for tone: InboxBucketHeaderPresentation.Tone) -> Color {
        switch tone {
        case .attention:
            return palette.attention.color
        case .neutral:
            return palette.foreground.color
        }
    }
}

/// Exact 1:1 RN `PendingApprovalCard` / `DecisionDurableCard` parity (`20pt` radius on `cardAlt`,
/// `16pt` plain custom answer `TextField`, borderless tonal option tiles, crisp pill CTAs).
public struct InboxDecisionCard: View {
    @Environment(\.goatPalette) private var palette
    public let item: InboxDecisionItem
    public let isBusy: Bool
    @Binding public var answerDraft: String
    public let onApprove: () -> Void
    public let onDeny: () -> Void
    public let onAnswer: (String) -> Void
    public let onSnooze: () -> Void
    public let onUnsnooze: () -> Void
    public let onMarkRead: () -> Void
    public let onOpenThread: () -> Void

    public init(
        item: InboxDecisionItem,
        isBusy: Bool,
        answerDraft: Binding<String>,
        onApprove: @escaping () -> Void,
        onDeny: @escaping () -> Void,
        onAnswer: @escaping (String) -> Void,
        onSnooze: @escaping () -> Void,
        onUnsnooze: @escaping () -> Void,
        onMarkRead: @escaping () -> Void,
        onOpenThread: @escaping () -> Void
    ) {
        self.item = item
        self.isBusy = isBusy
        self._answerDraft = answerDraft
        self.onApprove = onApprove
        self.onDeny = onDeny
        self.onAnswer = onAnswer
        self.onSnooze = onSnooze
        self.onUnsnooze = onUnsnooze
        self.onMarkRead = onMarkRead
        self.onOpenThread = onOpenThread
    }

    private var presentation: InboxItemPresentation {
        InboxItemPresentation.presentation(for: item)
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            headerRow

            Text(item.title)
                .font(.system(size: 17, weight: presentation.usesSemiboldTitle ? .semibold : .regular))
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)

            if item.kind == .approval && !item.summary.isEmpty {
                Text(item.summary)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .background(palette.screen.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            } else if !item.summary.isEmpty {
                Text(item.summary)
                    .font(.system(size: 13, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let snoozeLabel = item.snoozeUntilLabel {
                HStack(spacing: 6) {
                    Image(systemName: "moon.zzz")
                        .font(.system(size: 12))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                    Text(snoozeLabel)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }

            actionControls
        }
        .padding(16)
        .rnInboxCardStyle(palette, radius: 20)
        .opacity(isBusy ? 0.65 : 1.0)
    }

    private var headerRow: some View {
        HStack(spacing: 8) {
            if item.bucket == .needsYou {
                Circle()
                    .fill(palette.attention.color)
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)
            }
            if let symbolName = presentation.symbolName {
                Image(systemName: symbolName)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(kindColor(for: presentation.tone))
                    .accessibilityHidden(true)
            }
            Text(item.sourceLabel)
                .font(.system(size: 13, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            if item.requiresBiometricApproval {
                Image(systemName: "faceid")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityLabel("Requires Face ID")
            }
            if presentation.showsUnreadDot && item.bucket != .needsYou {
                Circle()
                    .fill(palette.foreground.color)
                    .frame(width: 6, height: 6)
                    .accessibilityLabel("Unread")
            }
            Spacer(minLength: 8)
            Text(item.ageLabel)
                .font(.system(size: 12, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
        }
    }

    @ViewBuilder
    private var actionControls: some View {
        switch item.bucket {
        case .snoozed:
            HStack(spacing: 8) {
                GoatPrimaryButton("Unsnooze", systemImage: "bell", isDisabled: isBusy, action: onUnsnooze)
                openThreadButton
                Spacer()
            }

        case .needsYou:
            if item.kind == .question {
                VStack(alignment: .leading, spacing: 10) {
                    if !item.quickAnswerOptions.isEmpty {
                        VStack(spacing: 8) {
                            ForEach(item.quickAnswerOptions, id: \.self) { option in
                                Button {
                                    onAnswer(option)
                                } label: {
                                    HStack(spacing: 10) {
                                        Text(option)
                                            .font(.system(size: 15, weight: .medium))
                                            .foregroundStyle(palette.foreground.color)
                                            .multilineTextAlignment(.leading)
                                        Spacer(minLength: 8)
                                        Image(systemName: "arrow.up.right")
                                            .font(.system(size: 12, weight: .medium))
                                            .foregroundStyle(palette.iconMuted.color)
                                            .accessibilityHidden(true)
                                    }
                                    .padding(.horizontal, 14)
                                    .padding(.vertical, 10)
                                    .frame(maxWidth: .infinity, minHeight: 46, alignment: .leading)
                                    .background(palette.groupedCard.color)
                                    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .disabled(isBusy)
                            }
                        }
                    }

                    HStack(spacing: 8) {
                        TextField("Type an answer…", text: $answerDraft)
                            .font(.system(size: 15, weight: .regular))
                            .foregroundStyle(palette.foreground.color)
                            .textFieldStyle(.plain)
                            .padding(.horizontal, 14)
                            .frame(minWidth: 0, maxWidth: .infinity, minHeight: 48)
                            .background(palette.groupedCard.color)
                            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                            .accessibilityLabel("Answer for \(item.title)")
                        InboxSendPill(
                            isEnabled: !isBusy && !answerDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        ) {
                            onAnswer(answerDraft)
                        }
                        openThreadButton
                    }
                }
            } else {
                HStack(spacing: 8) {
                    GoatPrimaryButton("Approve", isFullWidth: true, isDisabled: isBusy, action: onApprove)
                    GoatCardActionButton("Deny", isFullWidth: true, isDisabled: isBusy, action: onDeny)
                    GoatCardIconButton(
                        systemImage: "clock",
                        accessibilityLabel: "Snooze item",
                        isDisabled: isBusy,
                        action: onSnooze
                    )
                    openThreadButton
                }
            }

        case .running:
            HStack(spacing: 8) {
                GoatCardActionButton("Open thread", systemImage: "arrow.up.right", action: onOpenThread)
                GoatCardActionButton("Snooze", systemImage: "clock", isDisabled: isBusy, action: onSnooze)
                Spacer()
            }

        case .unreadDone:
            HStack(spacing: 8) {
                GoatPrimaryButton("Mark read", systemImage: "checkmark", isDisabled: isBusy, action: onMarkRead)
                GoatCardActionButton("Open thread", systemImage: "arrow.up.right", action: onOpenThread)
                Spacer()
            }
        }
    }

    private var openThreadButton: some View {
        GoatCardIconButton(
            systemImage: "arrow.up.right",
            accessibilityLabel: "Open thread",
            action: onOpenThread
        )
    }

    private func kindColor(for tone: InboxItemPresentation.Tone) -> Color {
        switch tone {
        case .attention:
            return palette.attention.color
        case .neutral:
            return item.kind == .runFailure ? palette.foregroundMuted.color : palette.icon.color
        }
    }
}

/// Sheet opened from the RN Inbox header `clock` button (`Decision history`).
struct InboxDecisionHistorySheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    let items: [InboxDecisionItem]
    let unreadCount: Int
    let onMarkAllRead: () -> Void
    let onOpenThread: (InboxDecisionItem) -> Void

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if unreadCount > 0 {
                        GoatPrimaryButton(
                            "Mark all read (\(unreadCount))",
                            systemImage: "checkmark",
                            isFullWidth: true
                        ) {
                            onMarkAllRead()
                            dismiss()
                        }
                    }

                    RNInsetListSection(title: "Recent activity") {
                        if items.isEmpty {
                            Text("No recent decisions recorded on this host.")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(16)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        } else {
                            ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                                Button {
                                    onOpenThread(item)
                                } label: {
                                    HStack(spacing: 12) {
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(item.title)
                                                .font(.system(size: 15, weight: .medium))
                                                .foregroundStyle(palette.foreground.color)
                                                .lineLimit(1)
                                            Text("\(item.bucket.rawValue) · \(item.sourceLabel)")
                                                .font(GoatTokens.Typography.caption)
                                                .foregroundStyle(palette.foregroundMuted.color)
                                                .lineLimit(1)
                                        }
                                        Spacer(minLength: 8)
                                        Text(item.ageLabel)
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                            .goatTabularDigits()
                                        Image(systemName: "chevron.right")
                                            .font(.system(size: 12, weight: .semibold))
                                            .foregroundStyle(palette.iconMuted.color)
                                    }
                                    .padding(.horizontal, 16)
                                    .padding(.vertical, 12)
                                    .frame(minHeight: 52)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)

                                if index < items.count - 1 {
                                    Rectangle()
                                        .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                                        .frame(height: 1)
                                        .padding(.leading, 16)
                                }
                            }
                        }
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Decision History")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }
}

/// Opaque colors for the Inbox answer `Send` pill. Disabled keeps an opaque recessed fill with a
/// muted label (>= 4.5:1 in Light and Dark) instead of fading the ink pill to 45% opacity.
struct InboxSendPillStyle {
    let background: GoatHexColor
    let foreground: GoatHexColor

    static func colors(isEnabled: Bool, palette: GoatColorPalette) -> InboxSendPillStyle {
        isEnabled
            ? InboxSendPillStyle(background: palette.primary, foreground: palette.primaryForeground)
            : InboxSendPillStyle(background: palette.groupedCard, foreground: palette.foregroundMuted)
    }
}

/// Inbox custom-answer `Send` pill (RN `InboxItemCard` send button) meeting the `44pt` touch floor.
struct InboxSendPill: View {
    @Environment(\.goatPalette) private var palette
    let isEnabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text("Send")
        }
        .buttonStyle(InboxSendPillButtonStyle(palette: palette))
        .disabled(!isEnabled)
        .accessibilityLabel("Send answer")
    }
}

/// Draws the Send pill's own enabled and disabled colors so the system never fades a disabled label.
private struct InboxSendPillButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    let palette: GoatColorPalette

    func makeBody(configuration: Configuration) -> some View {
        let style = InboxSendPillStyle.colors(isEnabled: isEnabled, palette: palette)
        configuration.label
            .font(GoatTokens.Typography.pill)
            .foregroundStyle(style.foreground.color)
            .padding(.horizontal, 16)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(style.background.color)
            .clipShape(Capsule())
            .contentShape(Capsule())
            .opacity(configuration.isPressed ? 0.8 : 1)
    }
}

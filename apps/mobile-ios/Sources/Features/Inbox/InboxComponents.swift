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
        HStack(spacing: 8) {
            Circle()
                .fill(bucketColor)
                .frame(width: 8, height: 8)
            Text(bucket.rawValue)
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            Spacer()
            Text("\(count)")
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
        }
        .padding(.horizontal, 4)
        .padding(.top, 4)
    }

    private var bucketColor: Color {
        switch bucket {
        case .needsYou:
            return palette.attention.color
        case .running:
            return palette.statusOnline.color
        case .unreadDone:
            return palette.focus.color
        case .snoozed:
            return palette.iconMuted.color
        }
    }
}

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

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            headerRow

            Text(item.title)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)

            Text(item.summary)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            if let snoozeLabel = item.snoozeUntilLabel {
                HStack(spacing: 6) {
                    Image(systemName: "moon.zzz")
                        .font(.system(size: 12))
                        .foregroundStyle(palette.iconMuted.color)
                    Text(snoozeLabel)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }

            actionControls
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
        .opacity(isBusy ? 0.65 : 1.0)
    }

    private var headerRow: some View {
        HStack(spacing: 8) {
            Image(systemName: kindSymbol)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(kindColor)
            Text(item.sourceLabel)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            if item.requiresBiometricApproval {
                Image(systemName: "faceid")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityLabel("Requires Face ID")
            }
            if item.isUnread {
                Circle()
                    .fill(palette.focus.color)
                    .frame(width: 6, height: 6)
                    .accessibilityLabel("Unread")
            }
            Spacer()
            Text(item.ageLabel)
                .font(GoatTokens.Typography.caption)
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
                VStack(alignment: .leading, spacing: 8) {
                    if !item.quickAnswerOptions.isEmpty {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(item.quickAnswerOptions, id: \.self) { option in
                                    GoatSecondaryButton(option, isDisabled: isBusy) {
                                        onAnswer(option)
                                    }
                                }
                            }
                        }
                    }
                    HStack(spacing: 8) {
                        TextField("Write an answer...", text: $answerDraft)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 12)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                        GoatPrimaryButton("Answer", isDisabled: isBusy || answerDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) {
                            onAnswer(answerDraft)
                        }
                        openThreadButton
                    }
                }
            } else {
                HStack(spacing: 8) {
                    GoatPrimaryButton("Approve", isFullWidth: true, isDisabled: isBusy, action: onApprove)
                    GoatSecondaryButton("Deny", isFullWidth: true, isDisabled: isBusy, action: onDeny)
                    Button(action: onSnooze) {
                        Image(systemName: "clock")
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color)
                            .clipShape(Circle())
                            .overlay(
                                Circle()
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                    }
                    .buttonStyle(.plain)
                    .disabled(isBusy)
                    .accessibilityLabel("Snooze item")
                    openThreadButton
                }
            }

        case .running:
            HStack(spacing: 8) {
                GoatSecondaryButton("Inspect live run", systemImage: "arrow.up.right", action: onOpenThread)
                GoatSecondaryButton("Snooze", systemImage: "clock", isDisabled: isBusy, action: onSnooze)
                Spacer()
            }

        case .unreadDone:
            HStack(spacing: 8) {
                GoatPrimaryButton("Mark read", systemImage: "checkmark", isDisabled: isBusy, action: onMarkRead)
                GoatSecondaryButton("Open thread", systemImage: "arrow.up.right", action: onOpenThread)
                Spacer()
            }
        }
    }

    private var openThreadButton: some View {
        Button(action: onOpenThread) {
            Image(systemName: "arrow.up.right")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(Circle())
                .overlay(
                    Circle()
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open thread")
    }

    private var kindSymbol: String {
        switch item.kind {
        case .approval:
            return "checkmark.shield"
        case .question:
            return "questionmark.bubble"
        case .pullRequestReview:
            return "arrow.triangle.pull"
        case .runFailure:
            return "exclamationmark.triangle"
        case .runningUpdate:
            return "bolt.fill"
        case .completedResult:
            return "checkmark.circle"
        }
    }

    private var kindColor: Color {
        switch item.kind {
        case .approval, .question, .pullRequestReview:
            return palette.attention.color
        case .runFailure:
            return palette.danger.color
        case .runningUpdate:
            return palette.statusOnline.color
        case .completedResult:
            return palette.focus.color
        }
    }
}

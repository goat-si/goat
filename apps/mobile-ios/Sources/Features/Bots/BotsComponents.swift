import SwiftUI

public struct BotRosterRowCard: View {
    @Environment(\.goatPalette) private var palette
    public let bot: BotRosterItem
    public let onOpenThread: () -> Void
    public let onQuickPrompt: () -> Void

    public init(
        bot: BotRosterItem,
        onOpenThread: @escaping () -> Void,
        onQuickPrompt: @escaping () -> Void
    ) {
        self.bot = bot
        self.onOpenThread = onOpenThread
        self.onQuickPrompt = onQuickPrompt
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button(action: onOpenThread) {
                HStack(alignment: .top, spacing: 12) {
                    ZStack(alignment: .topTrailing) {
                        GoatBotGlyphView(
                            size: 36,
                            inkColor: palette.icon.color,
                            eyeColor: palette.card.color
                        )
                        .padding(6)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))

                        if bot.needsYou {
                            Circle()
                                .fill(palette.attention.color)
                                .frame(
                                    width: GoatTokens.Layout.attentionDotSize,
                                    height: GoatTokens.Layout.attentionDotSize
                                )
                                .offset(x: 2, y: -2)
                        }
                    }

                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 6) {
                            Text(bot.name)
                                .font(GoatTokens.Typography.rowTitle)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            Circle()
                                .fill(activityColor)
                                .frame(width: 7, height: 7)
                            Text(activityLabel)
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(activityColor)
                        }
                        Text(bot.roleSummary)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                        HStack(spacing: 8) {
                            Text(bot.machineName)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                            if !bot.isOwnedAgent {
                                Text("Shared")
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(palette.groupedCard.color)
                                    .clipShape(Capsule())
                            }
                        }
                    }

                    Spacer(minLength: 8)

                    if bot.unreadCount > 0 {
                        Text("\(bot.unreadCount)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.primaryForeground.color)
                            .goatTabularDigits()
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(palette.primary.color)
                            .clipShape(Capsule())
                    }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if let schedule = bot.scheduleSummary {
                HStack(spacing: 8) {
                    Image(systemName: schedule.isEnabled ? "clock" : "pause.circle")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(schedule.isEnabled ? palette.iconMuted.color : palette.warning.color)
                    Text("\(schedule.cadenceLabel) · \(schedule.nextRunLabel)")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(1)
                    Spacer()
                    Text(schedule.lastOutcomeLabel)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 7)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            }

            HStack(spacing: 8) {
                GoatSecondaryButton("Quick prompt", systemImage: "bolt.horizontal", action: onQuickPrompt)
                if bot.activeThreadID != nil {
                    GoatSecondaryButton("Open thread", systemImage: "arrow.up.right", action: onOpenThread)
                }
                Spacer()
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private var activityColor: Color {
        switch bot.activityState {
        case .working:
            return palette.statusOnline.color
        case .needsAttention:
            return palette.attention.color
        case .idle:
            return palette.iconMuted.color
        case .offline:
            return palette.danger.color
        }
    }

    private var activityLabel: String {
        switch bot.activityState {
        case .working:
            return "Working"
        case .needsAttention:
            return "Needs you"
        case .idle:
            return "Idle"
        case .offline:
            return "Offline"
        }
    }
}

public struct BotQuickPromptSheetView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    public let bot: BotRosterItem
    @Bindable public var viewModel: BotsViewModel
    public let onSubmit: () -> Void

    private let starterPrompts = [
        "Summarize open pull requests and CI failures",
        "Check git status and run changed-scope tests",
        "Review pending approvals on this machine",
    ]

    public init(
        bot: BotRosterItem,
        viewModel: BotsViewModel,
        onSubmit: @escaping () -> Void
    ) {
        self.bot = bot
        self.viewModel = viewModel
        self.onSubmit = onSubmit
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 10) {
                        GoatBotGlyphView(size: 26, inkColor: palette.icon.color, eyeColor: palette.card.color)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Launch \(bot.name)")
                                .font(GoatTokens.Typography.sectionTitle)
                                .foregroundStyle(palette.foreground.color)
                            Text("\(bot.machineName) · \(bot.defaultModelLabel)")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }

                    TextField("Describe the task for \(bot.name)...", text: $viewModel.quickPromptText, axis: .vertical)
                        .lineLimit(3...8)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .padding(12)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Quick starters")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        ForEach(starterPrompts, id: \.self) { prompt in
                            Button {
                                viewModel.quickPromptText = prompt
                            } label: {
                                HStack {
                                    Text(prompt)
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foreground.color)
                                        .multilineTextAlignment(.leading)
                                    Spacer()
                                    Image(systemName: "arrow.up.left")
                                        .font(.system(size: 11))
                                        .foregroundStyle(palette.iconMuted.color)
                                }
                                .padding(10)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.groupedCard.color)
                                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    if case .failed(let error) = viewModel.quickLaunchState {
                        Text(error)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    GoatPrimaryButton(
                        viewModel.quickLaunchState == .launching ? "Launching..." : "Start thread",
                        systemImage: "arrow.up",
                        isFullWidth: true,
                        isDisabled: viewModel.quickLaunchState == .launching
                    ) {
                        onSubmit()
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Quick Prompt")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }
}

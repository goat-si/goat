import SwiftUI

/// Exact 1:1 RN `PinnedBotFace` (`66x66` face + `12x12` attention dot cutout + `14pt` medium label, zero card box).
struct PinnedBotFaceItem: View {
    @Environment(\.goatPalette) private var palette
    let bot: BotRosterItem
    let showStatusLine: Bool
    let onOpen: () -> Void
    let onQuickPrompt: () -> Void
    let onUnpin: (() -> Void)?

    var body: some View {
        Button(action: onOpen) {
            VStack(spacing: 10) {
                ZStack(alignment: .topTrailing) {
                    GoatBotGlyphView(
                        size: 66,
                        inkColor: palette.icon.color,
                        eyeColor: palette.screen.color
                    )

                    if bot.needsYou || bot.activityState == .needsAttention {
                        Circle()
                            .fill(palette.attention.color)
                            .frame(width: 12, height: 12)
                            .overlay(
                                Circle()
                                    .strokeBorder(palette.screen.color, lineWidth: 2)
                            )
                            .offset(x: 2, y: -2)
                    }
                }
                .frame(width: 66, height: 66)

                VStack(spacing: 2) {
                    Text(bot.name)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)

                    if showStatusLine {
                        Text(quietSubtitle)
                            .font(.system(size: 13, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                            .lineLimit(1)
                    }
                }
            }
            .frame(maxWidth: .infinity)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel)
        .contextMenu {
            Button("Message \(bot.name)", systemImage: "bubble.left", action: onQuickPrompt)
            if bot.activeThreadID != nil {
                Button("Open conversation", systemImage: "arrow.up.right", action: onOpen)
            }
            if let onUnpin {
                Button("Unpin", systemImage: "pin.slash", action: onUnpin)
            }
        }
    }

    private var quietSubtitle: String {
        if let activity = BotActivityPresentation.presentation(for: bot.activityState) {
            return "\(activity.label) · \(bot.machineName)"
        }
        return bot.roleSummary.isEmpty ? bot.machineName : bot.roleSummary
    }

    private var accessibilityLabel: String {
        if showStatusLine {
            return "Open \(bot.name). \(quietSubtitle)"
        }
        if bot.needsYou || bot.activityState == .needsAttention {
            return "Open \(bot.name), needs you"
        }
        return "Open \(bot.name)"
    }
}

/// Exact 1:1 RN flat `BotRow` (`BotsTabScreen.tsx:259-317`) — zero outer card, zero grey inline action buttons,
/// `34x34` face, `16pt` semibold name, concise status pill ONLY when working/needs-you/offline, trailing chevron.
public struct BotRosterRowCard: View {
    @Environment(\.goatPalette) private var palette
    public let bot: BotRosterItem
    public let showTrailingDivider: Bool
    public let onOpenThread: () -> Void
    public let onQuickPrompt: () -> Void
    public let onTogglePin: (() -> Void)?

    public init(
        bot: BotRosterItem,
        showTrailingDivider: Bool = true,
        onOpenThread: @escaping () -> Void,
        onQuickPrompt: @escaping () -> Void,
        onTogglePin: (() -> Void)? = nil
    ) {
        self.bot = bot
        self.showTrailingDivider = showTrailingDivider
        self.onOpenThread = onOpenThread
        self.onQuickPrompt = onQuickPrompt
        self.onTogglePin = onTogglePin
    }

    public var body: some View {
        let activity = BotActivityPresentation.presentation(for: bot.activityState)
        let showsNeedsYou = bot.needsYou || bot.activityState == .needsAttention

        Button(action: onOpenThread) {
            VStack(spacing: 0) {
                HStack(alignment: .center, spacing: 14) {
                    ZStack(alignment: .topTrailing) {
                        GoatBotGlyphView(
                            size: 34,
                            inkColor: palette.icon.color,
                            eyeColor: palette.screen.color
                        )

                        if showsNeedsYou {
                            Circle()
                                .fill(palette.attention.color)
                                .frame(width: 10, height: 10)
                                .overlay(
                                    Circle()
                                        .strokeBorder(palette.screen.color, lineWidth: 2)
                                )
                                .offset(x: 2, y: -2)
                        }
                    }
                    .frame(width: 34, height: 34)

                    VStack(alignment: .leading, spacing: 4) {
                        Text(bot.name)
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)

                        if let activity {
                            HStack(spacing: 6) {
                                Circle()
                                    .fill(activityColor(for: activity.tone))
                                    .frame(width: 7, height: 7)
                                    .accessibilityHidden(true)
                                Text("\(activity.label) · \(bot.machineName)")
                                    .font(.system(
                                        size: 12,
                                        weight: activity.tone == .attention ? .medium : .regular
                                    ))
                                    .foregroundStyle(
                                        activity.tone == .attention
                                            ? palette.foreground.color
                                            : palette.foregroundMuted.color
                                    )
                                    .lineLimit(1)
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 3)
                            .background(palette.groupedCard.color)
                            .clipShape(Capsule())
                            .overlay(
                                Capsule()
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                        } else {
                            Text(quietSubtitle)
                                .font(.system(size: 13, weight: .regular))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                                .lineLimit(1)
                        }
                    }

                    Spacer(minLength: 8)

                    Image(systemName: "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 12)
                .frame(minHeight: 64, alignment: .leading)

                if showTrailingDivider {
                    Rectangle()
                        .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                        .frame(height: 1)
                        .padding(.leading, 68)
                }
            }
            .background(palette.screen.color)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(rowAccessibilityLabel)
        .accessibilityHint(bot.activeThreadID != nil ? "Opens active conversation" : "Starts a prompt")
        .contextMenu {
            Button("Message \(bot.name)", systemImage: "bubble.left", action: onQuickPrompt)
            if bot.activeThreadID != nil {
                Button("Open conversation", systemImage: "arrow.up.right", action: onOpenThread)
            }
            if let onTogglePin {
                Button("Pin to top", systemImage: "pin", action: onTogglePin)
            }
        }
    }

    private var quietSubtitle: String {
        if !bot.roleSummary.isEmpty {
            return "\(bot.roleSummary) · \(bot.machineName)"
        }
        return bot.machineName
    }

    private func activityColor(for tone: BotActivityPresentation.Tone) -> Color {
        switch tone {
        case .neutral:
            return palette.foreground.color
        case .attention:
            return palette.attention.color
        case .danger:
            return palette.danger.color
        }
    }

    private var rowAccessibilityLabel: String {
        var parts = [bot.name]
        if let activity = BotActivityPresentation.presentation(for: bot.activityState) {
            parts.append(activity.label)
        }
        parts.append(bot.machineName)
        if bot.unreadCount > 0 {
            parts.append("\(bot.unreadCount) unread")
        }
        parts.append(bot.roleSummary)
        return parts.joined(separator: ", ")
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
                        GoatBotGlyphView(size: 26, inkColor: palette.icon.color, eyeColor: palette.screen.color)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Message \(bot.name)")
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
                        .textFieldStyle(.plain)
                        .padding(14)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .accessibilityLabel("Task prompt for \(bot.name)")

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
                                .padding(12)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.groupedCard.color)
                                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                            }
                            .buttonStyle(.plain)
                            .accessibilityHint("Fills prompt text")
                        }
                    }

                    if case .failed(let error) = viewModel.quickLaunchState {
                        Text(error)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    GoatPrimaryButton(
                        viewModel.quickLaunchState == .launching ? "Launching…" : "Start thread",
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
            .navigationTitle("Message Bot")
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

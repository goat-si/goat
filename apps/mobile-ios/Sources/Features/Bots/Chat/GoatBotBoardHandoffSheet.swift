import SwiftUI

/// Handoff details of one work thread: the bot's goal, outcomes and members, and Join board (RN MobileBoardHandoff.tsx).
struct GoatBotBoardHandoffSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    let model: GoatBotBoardHandoffModel
    let onOpenThread: () -> Void
    @State private var isConfirming = false

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        NavigationStack {
            Form {
                if let peek = model.peek {
                    if peek.exists { board(peek) } else { quiet(BotL10n.noBoardYet(effectiveLocale)) }
                } else if let error = model.loadError {
                    Text(error).font(.footnote).foregroundStyle(palette.danger.color)
                    Button(BotL10n.tryAgain(effectiveLocale)) { Task { await model.load() } }
                } else {
                    ProgressView().frame(maxWidth: .infinity)
                }
                actions
            }
            .tint(palette.foreground.color)
            .scrollContentBackground(.hidden)
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(BotL10n.handoffDetails(effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatBotParityCopy(effectiveLocale).close) { dismiss() }
                }
            }
        }
        .task { await model.load() }
        .alert(BotL10n.joinBoardFor(model.botName, effectiveLocale), isPresented: $isConfirming) {
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
            Button(BotL10n.joinBoard(effectiveLocale)) { Task { await model.join() } }
        } message: {
            Text(model.workTitle)
        }
    }

    @ViewBuilder
    private func board(_ peek: GoatBotBoardPeek) -> some View {
        if peek.goalTitle != nil || peek.goalLine != nil {
            Section(BotL10n.goal(effectiveLocale)) {
                if let title = peek.goalTitle { Text(title).foregroundStyle(palette.foreground.color) }
                if let line = peek.goalLine { quiet(line) }
            }
        }
        if !peek.outcomes.isEmpty {
            Section("\(BotL10n.outcomes(effectiveLocale)) \(peek.outcomes.count)") {
                ForEach(peek.outcomes) { Text($0.text).foregroundStyle(palette.foreground.color) }
            }
        }
        if !peek.members.isEmpty {
            Section(BotL10n.members(effectiveLocale)) {
                ForEach(peek.members) { Text(model.name($0)).foregroundStyle(palette.foreground.color).lineLimit(1) }
            }
        }
    }

    private var actions: some View {
        Section {
            Button(BotL10n.openThread(effectiveLocale)) {
                dismiss()
                onOpenThread()
            }
            if model.peek?.canJoin == true {
                Button { isConfirming = true } label: {
                    HStack {
                        Text(BotL10n.joinBoard(effectiveLocale))
                        if model.isJoining {
                            Spacer()
                            ProgressView()
                        }
                    }
                }
                .disabled(model.isJoining)
            }
            if let error = model.joinError {
                Text(error).font(.footnote).foregroundStyle(palette.danger.color)
            }
        } header: {
            Text(model.workTitle).lineLimit(1)
        } footer: {
            if model.peek?.isReadOnly == true { Text(BotL10n.boardReadOnly(effectiveLocale)) }
        }
    }

    private func quiet(_ words: String) -> some View {
        Text(words).foregroundStyle(palette.foregroundMuted.color)
    }
}

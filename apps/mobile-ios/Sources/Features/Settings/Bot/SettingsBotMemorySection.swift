import SwiftUI

// RN: SettingsGoatBotRouteScreen.tsx:480-573; goat2SessionActions.ts:48-94.
struct SettingsBotMemorySection: View {
    @Environment(\.locale) private var locale
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable var model: SettingsBotProfileModel
    @State private var candidate: SettingsBotProfile?
    var body: some View {
        if let snapshot = model.snapshot {
            let bots = snapshot.bots.filter { !$0.archived }
            if !bots.isEmpty {
                if snapshot.supportsMemoryIsolation {
                    Section(GoatL10n.sourceText("Memory", locale: copyLocale)) {
                        ForEach(bots) { bot in
                            Toggle(GoatL10n.sourceText("Keep \(bot.name)'s memory separate", locale: copyLocale), isOn: Binding(
                                get: { model.memoryIsSeparate(bot) },
                                set: { value in Task { await model.setMemoryIsolation(botID: bot.id, excluded: value) } }
                            )).disabled(!snapshot.connected || !snapshot.writable || model.busy)
                            Text(GoatL10n.sourceText("It won't read USER.md or the shared MEMORY.md. Takes effect with its next message.", locale: copyLocale))
                                .font(.footnote)
                        }
                    }
                }
                Section(GoatL10n.sourceText("Session and memory", locale: copyLocale)) {
                    ForEach(bots) { bot in
                        if bot.sessionThreadID != nil {
                            Button { Task { await model.resetSession(botID: bot.id) } } label: {
                                Label(bots.count == 1 ? GoatL10n.sourceText("Reset session", locale: copyLocale) : GoatL10n.sourceText("Reset \(bot.name)'s session", locale: copyLocale), systemImage: "arrow.clockwise")
                            }.disabled(!snapshot.connected || model.busy)
                        }
                    }
                    ForEach(bots) { bot in
                        Button(role: .destructive) {
                            candidate = bot
                        } label: {
                            Label(bots.count == 1 ? GoatL10n.sourceText("Reset bot memory", locale: copyLocale) : GoatL10n.sourceText("Reset \(bot.name)'s memory", locale: copyLocale), systemImage: "trash")
                        }.disabled(!snapshot.connected || model.busy)
                    }
                    if let feedback = model.feedback { Text(SettingsBotSentence.text(feedback, locale: copyLocale)) }
                    if let error = model.error { Text(SettingsBotSentence.text(error, locale: copyLocale)) }
                }
                .alert(GoatL10n.sourceText("Reset \(candidate?.name ?? "")'s memory?", locale: copyLocale), isPresented: Binding(
                    get: { candidate != nil }, set: { if !$0 { candidate = nil } }
                )) {
                    Button(GoatL10n.sourceText("Cancel", locale: copyLocale), role: .cancel) { candidate = nil }
                    Button(GoatL10n.sourceText("Reset bot memory", locale: copyLocale), role: .destructive) {
                        if let bot = candidate { Task { await model.resetMemory(botID: bot.id, confirmed: true) } }
                        candidate = nil
                    }
                } message: {
                    Text(GoatL10n.sourceText("Wipes the bot's MEMORY.md, bot-scoped episodic and semantic memory records, search index entries, and live injected memory. Keeps bot configuration, instructions, routines, shared global memory, other bots' memory, and your chat transcript.", locale: copyLocale))
                }
            }
        }
    }
}

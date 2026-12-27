import SwiftUI

// RN: SettingsGoatBotRouteScreen.tsx:334-355, 434-474.
struct SettingsBotMembersSection: View {
    @Environment(\.locale) private var locale
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable var model: SettingsBotProfileModel
    @State private var archiveCandidate: SettingsBotProfile?
    @State private var archivedOpen = false
    var body: some View {
        if let snapshot = model.snapshot {
            let active = snapshot.bots.filter { !$0.isMain && !$0.archived }
            let archived = snapshot.bots.filter { !$0.isMain && $0.archived }
            if !active.isEmpty {
                Section(GoatL10n.sourceText("Member bots", locale: copyLocale)) {
                    ForEach(active) { bot in
                        Button { archiveCandidate = bot } label: {
                            HStack { Label(bot.name, systemImage: "archivebox"); Spacer(); Text(GoatL10n.sourceText("Archive", locale: copyLocale)) }
                        }.disabled(!snapshot.connected || !snapshot.canManage || model.busy)
                    }
                }
                .alert(GoatL10n.sourceText("Archive \(archiveCandidate?.name ?? "")?", locale: copyLocale), isPresented: Binding(
                    get: { archiveCandidate != nil }, set: { if !$0 { archiveCandidate = nil } }
                )) {
                    Button(GoatL10n.sourceText("Cancel", locale: copyLocale), role: .cancel) { archiveCandidate = nil }
                    Button(GoatL10n.sourceText("Archive", locale: copyLocale), role: .destructive) {
                        if let bot = archiveCandidate { Task { await model.setArchived(botID: bot.id, archived: true, confirmed: true) } }
                        archiveCandidate = nil
                    }
                } message: { Text(GoatL10n.sourceText("It stops answering. Its conversation is kept and you can restore it from Archived.", locale: copyLocale)) }
            }
            if !archived.isEmpty {
                Section(GoatL10n.sourceText("Archived bots", locale: copyLocale)) {
                    DisclosureGroup(GoatL10n.sourceText("Archived (\(archived.count))", locale: copyLocale), isExpanded: $archivedOpen) {
                        ForEach(archived) { bot in
                            Button { Task { await model.setArchived(botID: bot.id, archived: false, confirmed: false) } } label: {
                                HStack { Label(bot.name, systemImage: "arrow.uturn.backward"); Spacer(); Text(GoatL10n.sourceText("Restore", locale: copyLocale)) }
                            }.disabled(!snapshot.connected || !snapshot.canManage || model.busy)
                        }
                        Text(GoatL10n.sourceText("Archived bots keep their conversation until restored or permanently deleted. To delete a bot permanently, use GOAT on its host computer.", locale: copyLocale))
                    }
                }
            }
            if let error = model.error { Section { Text(SettingsBotSentence.text(error, locale: copyLocale)) } }
        }
    }
}

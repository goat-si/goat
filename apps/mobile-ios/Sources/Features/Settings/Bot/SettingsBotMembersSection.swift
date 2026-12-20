import SwiftUI

// RN: SettingsGoatBotRouteScreen.tsx:334-355, 434-474.
struct SettingsBotMembersSection: View {
    @Bindable var model: SettingsBotProfileModel
    @State private var archiveCandidate: SettingsBotProfile?
    @State private var archivedOpen = false
    var body: some View {
        if let snapshot = model.snapshot {
            let active = snapshot.bots.filter { !$0.isMain && !$0.archived }
            let archived = snapshot.bots.filter { !$0.isMain && $0.archived }
            if !active.isEmpty {
                Section("Member bots") {
                    ForEach(active) { bot in
                        Button { archiveCandidate = bot } label: {
                            HStack { Label(bot.name, systemImage: "archivebox"); Spacer(); Text("Archive") }
                        }.disabled(!snapshot.connected || !snapshot.canManage || model.busy)
                    }
                }
                .alert("Archive \(archiveCandidate?.name ?? "")?", isPresented: Binding(
                    get: { archiveCandidate != nil }, set: { if !$0 { archiveCandidate = nil } }
                )) {
                    Button("Cancel", role: .cancel) { archiveCandidate = nil }
                    Button("Archive", role: .destructive) {
                        if let bot = archiveCandidate { Task { await model.setArchived(botID: bot.id, archived: true, confirmed: true) } }
                        archiveCandidate = nil
                    }
                } message: { Text("It stops answering. Its conversation is kept and you can restore it from Archived.") }
            }
            if !archived.isEmpty {
                Section("Archived bots") {
                    DisclosureGroup("Archived (\(archived.count))", isExpanded: $archivedOpen) {
                        ForEach(archived) { bot in
                            Button { Task { await model.setArchived(botID: bot.id, archived: false, confirmed: false) } } label: {
                                HStack { Label(bot.name, systemImage: "arrow.uturn.backward"); Spacer(); Text("Restore") }
                            }.disabled(!snapshot.connected || !snapshot.canManage || model.busy)
                        }
                        Text("Archived bots keep their conversation until restored or permanently deleted. To delete a bot permanently, use GOAT on its host computer.")
                    }
                }
            }
            if let error = model.error { Section { Text(error) } }
        }
    }
}

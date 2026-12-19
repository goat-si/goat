import SwiftUI

// RN: MobileBotChannelsByobParts.tsx:80-241, 250-449.
struct SettingsChannelBindings: View {
    @Bindable var model: SettingsBotChannelsModel
    let connection: SettingsBotChannelConnection
    @State private var open = false
    @State private var scope = ""
    @State private var bot = ""
    @State private var validation: String?
    init(model: SettingsBotChannelsModel, connection: SettingsBotChannelConnection) {
        self.model = model; self.connection = connection
        _open = State(initialValue: !connection.bindings.isEmpty)
    }
    var body: some View {
        DisclosureGroup("Bot bindings (\(connection.bindings.count))", isExpanded: $open) {
            ForEach(connection.bindings, id: \.scopeID) { binding in
                HStack {
                    Text("\(binding.scopeID) · \(binding.botID)")
                    Spacer()
                    Button("Remove") { save(connection.bindings.filter { $0.scopeID != binding.scopeID }) }
                }
            }
            TextField("Channel or chat ID", text: $scope)
            TextField("Bot ID", text: $bot)
            Button("Add binding") {
                let scopeID = connection.platform == .slack ? scope.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() : scope.trimmingCharacters(in: .whitespacesAndNewlines)
                let botID = bot.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !scopeID.isEmpty, !botID.isEmpty else { validation = "Enter both a channel/chat ID and a bot ID."; return }
                guard !connection.bindings.contains(where: { $0.scopeID == scopeID }) else { validation = "That channel or chat already has a bot binding."; return }
                save(connection.bindings + [.init(scopeID: scopeID, botID: botID)])
                scope = ""; bot = ""; validation = nil
            }
            if let validation { Text(validation) }
        }.disabled(model.isBusy(platform: connection.platform, connectionID: connection.id))
    }
    private func save(_ bindings: [SettingsBotChannelBinding]) {
        Task { await model.run(.updateRouting(platform: connection.platform, connectionID: connection.id, bindings: bindings)) }
    }
}

struct SettingsChannelCustomBot: View {
    @Bindable var model: SettingsBotChannelsModel
    let platform: SettingsBotChannelPlatform
    let connections: [SettingsBotChannelConnection]
    @State private var open = false
    @State private var editingID: String?
    @State private var botToken = ""
    @State private var appToken = ""
    @State private var signingSecret = ""
    @State private var validation: String?
    private var customBots: [SettingsBotChannelConnection] { connections.filter { $0.mode == "byob" } }
    var body: some View {
        DisclosureGroup(customBots.isEmpty ? "Add custom bot (BYOB)" : "Custom BYOB bots (\(customBots.count))", isExpanded: $open) {
            if !customBots.isEmpty {
                Picker("Bot", selection: $editingID) {
                    Text("Add another bot").tag(Optional<String>.none)
                    ForEach(customBots) { bot in Text(bot.name).tag(Optional(bot.id)) }
                }
            }
            SecureField("Bot token", text: $botToken)
            if platform == .slack {
                SecureField("App token", text: $appToken)
                SecureField("Signing secret (optional)", text: $signingSecret)
            }
            if let validation { Text(validation) }
            Button(SettingsChannelPresentation.customBotSaveLabel(editing: editingID != nil, saving: model.isConfiguring(platform))) {
                let bot = botToken.trimmingCharacters(in: .whitespacesAndNewlines)
                let app = appToken.trimmingCharacters(in: .whitespacesAndNewlines)
                let signing = signingSecret.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !bot.isEmpty else { validation = "Paste a bot token to continue."; return }
                guard platform != .slack || !app.isEmpty else { validation = "Slack BYOB requires both an App token and Bot token."; return }
                Task {
                    let saved = await model.run(.configureByob(platform: platform, connectionID: editingID, botToken: bot, appToken: app.isEmpty ? nil : app, signingSecret: signing.isEmpty ? nil : signing))
                    if saved { botToken = ""; appToken = ""; signingSecret = ""; editingID = nil; validation = nil }
                }
            }
        }.disabled(model.isConfiguring(platform))
    }
}

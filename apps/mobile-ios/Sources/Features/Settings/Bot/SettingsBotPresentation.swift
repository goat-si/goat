import Foundation

/// The value on the GOAT Bot Profile row (SettingsGoatBotRouteScreen.tsx:369-390). The row is always drawn; with no
/// main bot it reads "GOAT Bot" and is disabled, and the value says why.
enum SettingsBotProfileRow {
    static func value(snapshot: SettingsBotProfileSnapshot?, loadFailed: Bool) -> String {
        if loadFailed { return GoatL10n.sourceText("Couldn't load") }
        guard let snapshot else { return GoatL10n.sourceText("Loading…") }
        if !snapshot.connected { return GoatL10n.sourceText("Offline") }
        guard snapshot.bots.contains(where: { $0.isMain }) else { return GoatL10n.sourceText("Not started yet") }
        return snapshot.writable ? GoatL10n.sourceText("Edit") : GoatL10n.sourceText("Permission required")
    }
}

/// One backup model row (MobileBackupModelsSection.tsx:144-162): its place in the order, then its provider, marked
/// when it is another provider than the bot's own model.
struct SettingsBotBackupRow: Equatable {
    let title: String
    let subtitle: String
    init(index: Int, fallback: SettingsBotFallback, selected: SettingsBotModelChoice) {
        title = "\(index + 1). \(fallback.selection.label)"
        let provider = fallback.selection.providerLabel
        subtitle = fallback.selection.instanceID == selected.instanceID
            ? GoatL10n.sourceText("\(provider) · Remove") : GoatL10n.sourceText("\(provider) · another provider · Remove")
    }
}

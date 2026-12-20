import Foundation

/// The value on the GOAT Bot Profile row (SettingsGoatBotRouteScreen.tsx:369-390). The row is always drawn; with no
/// main bot it reads "GOAT Bot" and is disabled, and the value says why.
enum SettingsBotProfileRow {
    static func value(snapshot: SettingsBotProfileSnapshot?, loadFailed: Bool) -> String {
        if loadFailed { return "Couldn't load" }
        guard let snapshot else { return "Loading…" }
        if !snapshot.connected { return "Offline" }
        guard snapshot.bots.contains(where: { $0.isMain }) else { return "Not started yet" }
        return snapshot.writable ? "Edit" : "Permission required"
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
            ? "\(provider) · Remove" : "\(provider) · another provider · Remove"
    }
}

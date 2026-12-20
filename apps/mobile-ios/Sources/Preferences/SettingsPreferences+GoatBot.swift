import Foundation

/// The two RN writers of the device's GOAT Bot selection. SettingsPreferences is the only writer of goat.preferences,
/// so the live client's reads (GoatBotDeviceSelection.read) always see the saved choice.
extension SettingsPreferences {
    /// RN useMobileGoatBotSession.ts:805 savePreferences({ goatBotRef }): the bot confirmed on its computer. A pick on
    /// that same computer then keeps the bot (RN mobileGoatBotSelection).
    public func saveGoatBot(_ ref: SettingsGoatBotRef) {
        update { $0.goatBotRef = ref }
    }

    /// RN switchBotComputer (useMobileGoatBotHomeSettings.ts:97-101): on hosts without Home claims, this device's bot
    /// answers on [environmentID] from now on. Claims move with changeBotSettingsHome instead.
    public func switchGoatBotComputer(to environmentID: String, homeSupported: Bool) {
        guard !homeSupported, !environmentID.isEmpty else { return }
        update { $0.goatBotEnvironmentId = environmentID }
    }
}

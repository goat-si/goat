package si.goat.mobile.features.settings.bot

import si.goat.mobile.features.bots.LiveGoatBotParityCalls
import si.goat.mobile.features.bots.pool.BotHostStatusStore
import si.goat.mobile.features.bots.pool.BotPoolMachine
import si.goat.mobile.features.settings.LiveSettingsSuiteService

/**
 * The computers the main bot can work on. Null when its computer does not keep such a choice, and over a relay, where the bot arrives
 * without it.
 */
internal fun LiveSettingsSuiteService.mainBotWorkMachines(environmentId: String): List<BotPoolMachine>? {
    if (!runtime.isDirectlyConnected(environmentId)) return null
    if (BotHostStatusStore.current(environmentId)?.executionMachineDefaults != true) return null
    return LiveGoatBotParityCalls.machines(environmentId, runtime)
}

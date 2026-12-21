package si.goat.mobile.preview

import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterSnapshot

/** Preview-only roster fixtures for RN features/workspace/BotsTabScreen.tsx:700-760. */
internal fun previewBotRoster(): BotRosterSnapshot {
    val bots = listOf(
        BotRosterEntry("main", "GOAT", isMain = true, avatar = "goat", hasSession = true),
        BotRosterEntry("bot-android", "Android Release Bot", purpose = "Android releases", avatar = "bean", hasSession = true, waiting = true),
        BotRosterEntry("bot-docs", "Docs Bot", purpose = "Documentation", avatar = "hex", hasSession = true, working = true),
    ) + (1..8).map { BotRosterEntry("bot-$it", "Bot $it", purpose = "Member bot", avatar = "squircle", hasSession = true,
        working = it == 1, waiting = it == 2) }
    return BotRosterSnapshot(entries = bots, phase = BotRosterPhase.READY, environmentId = "host-mac-lan",
        computerLabel = "Mac Studio (Office)", connected = true, canCreate = true, supportsMembers = true)
}

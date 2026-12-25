package si.goat.mobile.features.settings

import org.json.JSONObject

/** Read-only defaults when native settings are unavailable; commands cannot be created. */
internal class UnavailableSettingsStore : RustSettingsSuiteStoreBinding {
    private fun unavailable(): Nothing = throw IllegalStateException("Native settings store is unavailable")
    override fun schemaVersion() = RustWave2SettingsAdapter.SCHEMA_VERSION
    override fun listEnvironments() = emptyList<String>()
    override fun revision(environmentId: String) = 0L
    override fun removeEnvironment(environmentId: String): Boolean = unavailable()
    override fun hydrateSectionJson(environmentId: String, section: RustSettingsSection, payloadJson: String): RustSettingsSnapshotEnvelope = unavailable()
    override fun mergeNotificationPreferencesJson(environmentId: String, patchJson: String): RustSettingsSnapshotEnvelope = unavailable()
    override fun snapshotEnvironmentJson(environmentId: String): RustSettingsSnapshotEnvelope =
        envelope(environmentId, JSONObject().put("notifications", defaultNotifications()))
    override fun snapshotSectionJson(environmentId: String, section: RustSettingsSection): RustSettingsSnapshotEnvelope =
        envelope(environmentId, JSONObject().put("section", section.wire).put("data", if (section == RustSettingsSection.NOTIFICATIONS) defaultNotifications() else JSONObject()))
    private fun envelope(id: String, obj: JSONObject): RustSettingsSnapshotEnvelope {
        obj.put("schemaVersion", schemaVersion()).put("environmentId", id).put("revision", 0)
        return RustSettingsSnapshotEnvelope(schemaVersion(), id, 0L, obj.toString())
    }
    private fun defaultNotifications() = JSONObject().put("turnCompleteMode", "unfocused")
        .put("phoneOnlyWhenAway", false).put("awayAfterSecs", 60).put("heldEscalationSecs", 30).put("muteExemptNeedsYou", true)
    override fun buildRotateWebhookToken(reqId: String, clientRequestId: String, scheduledTaskId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildListWebhookDeliveries(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String?): RustSettingsFrameEnvelope = unavailable()
    override fun buildReplayWebhookDelivery(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildTestWebhookTask(reqId: String, clientRequestId: String, scheduledTaskId: String, body: String?): RustSettingsFrameEnvelope = unavailable()
    override fun buildListAppEventCatalog(reqId: String, clientRequestId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildListAppEventAttempts(reqId: String, clientRequestId: String, scheduledTaskId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildTestAppEventTask(reqId: String, clientRequestId: String, scheduledTaskId: String, text: String?): RustSettingsFrameEnvelope = unavailable()
    override fun buildListComputerUseApps(reqId: String, clientRequestId: String, threadId: String, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildResumeComputerUse(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildStopComputerUse(reqId: String, clientRequestId: String, reason: String?, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildRevokeComputerUseApp(reqId: String, clientRequestId: String, threadId: String, app: String, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildComputerUsePermissions(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?): RustSettingsFrameEnvelope = unavailable()
    override fun buildRescanGlobalSkills(reqId: String, clientRequestId: String, threadId: String?, machine: RustSettingsMachineRef?, cwd: String?, includeBuiltIn: Boolean?): RustSettingsFrameEnvelope = unavailable()
    override fun buildListBotNotes(reqId: String, clientRequestId: String, botId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildWriteBotNotes(reqId: String, clientRequestId: String, botId: String, text: String, expectedRevision: String?): RustSettingsFrameEnvelope = unavailable()
    override fun buildFleetUpdateCheck(reqId: String, clientRequestId: String, includeRuntimes: Boolean?, force: Boolean?, hosts: List<String>?): RustSettingsFrameEnvelope = unavailable()
    override fun buildReadAppearance(reqId: String, clientRequestId: String): RustSettingsFrameEnvelope = unavailable()
    override fun buildProactiveActionJson(reqId: String, clientRequestId: String, actionJson: String): RustSettingsFrameEnvelope = unavailable()
}

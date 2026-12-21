package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.ConversationFindHandle
import expo.modules.goatpenrs.core.DeepLinkRouterHandle
import expo.modules.goatpenrs.core.DiagnosticsCollectorHandle
import expo.modules.goatpenrs.core.FfiAgentVisibilityScope
import expo.modules.goatpenrs.core.FfiClientPreferences
import expo.modules.goatpenrs.core.FfiCorePlatformException
import expo.modules.goatpenrs.core.FfiDeepLinkTarget
import expo.modules.goatpenrs.core.FfiDiagnosticEntry
import expo.modules.goatpenrs.core.FfiDiagnosticField
import expo.modules.goatpenrs.core.FfiDiagnosticSeverity
import expo.modules.goatpenrs.core.FfiDismissDirective
import expo.modules.goatpenrs.core.FfiDispatchOutcome
import expo.modules.goatpenrs.core.FfiIncomingNotification
import expo.modules.goatpenrs.core.FfiMemoryBucket
import expo.modules.goatpenrs.core.FfiMemoryEntry
import expo.modules.goatpenrs.core.FfiMemoryEntryKind
import expo.modules.goatpenrs.core.FfiMemoryScope
import expo.modules.goatpenrs.core.FfiNotificationActionKind
import expo.modules.goatpenrs.core.FfiNotificationCategory
import expo.modules.goatpenrs.core.FfiNotificationPrivacyMode
import expo.modules.goatpenrs.core.FfiNotificationSource
import expo.modules.goatpenrs.core.FfiNotificationTap
import expo.modules.goatpenrs.core.FfiPendingMemoryMutation
import expo.modules.goatpenrs.core.FfiNotificationException
import expo.modules.goatpenrs.core.FfiPushPlatform
import expo.modules.goatpenrs.core.FfiPushRegistrationRecord
import expo.modules.goatpenrs.core.FfiRegisterPushInput
import expo.modules.goatpenrs.core.FfiSettingsFrameEnvelope
import expo.modules.goatpenrs.core.FfiSettingsMachineRef
import expo.modules.goatpenrs.core.FfiSettingsSection
import expo.modules.goatpenrs.core.FfiSettingsSnapshotEnvelope
import expo.modules.goatpenrs.core.FfiTapRouteOutcome
import expo.modules.goatpenrs.core.FfiThemePreference
import expo.modules.goatpenrs.core.MemoryStoreHandle
import expo.modules.goatpenrs.core.NotificationCoordinatorHandle
import expo.modules.goatpenrs.core.PreferencesStoreHandle
import expo.modules.goatpenrs.core.SettingsSuiteStoreHandle
import expo.modules.goatpenrs.core.parseDeepLinkUrl
import expo.modules.goatpenrs.core.redactDiagnosticText as nativeRedactDiagnosticText
import expo.modules.goatpenrs.core.wireClassifyRpcErrorJson as nativeWireClassifyRpcErrorJson
import expo.modules.goatpenrs.core.wireFormatRelativeTimeJson as nativeWireFormatRelativeTimeJson
import expo.modules.goatpenrs.core.wireParseHostScopedIdJson as nativeWireParseHostScopedIdJson
import expo.modules.goatpenrs.core.wireRedactDiagnosticsJson as nativeWireRedactDiagnosticsJson
import expo.modules.goatpenrs.core.wireRedactDiagnosticsText as nativeWireRedactDiagnosticsText
import expo.modules.goatpenrs.core.wireSortPriorityThreadsJson as nativeWireSortPriorityThreadsJson
import java.net.URLEncoder
import si.goat.mobile.core.push.RustDiagnosticEntry
import si.goat.mobile.core.push.RustDiagnosticSeverity
import si.goat.mobile.core.push.RustDiagnosticsCollector
import si.goat.mobile.core.push.RustDismissDirective
import si.goat.mobile.core.push.RustIncomingNotification
import si.goat.mobile.core.push.RustNotificationActionKind
import si.goat.mobile.core.push.RustNotificationCategory
import si.goat.mobile.core.push.RustNotificationCoordinator
import si.goat.mobile.core.push.RustNotificationDecision
import si.goat.mobile.core.push.RustNotificationPrivacyMode
import si.goat.mobile.core.push.RustNotificationSource
import si.goat.mobile.core.push.RustNotificationTap
import si.goat.mobile.core.push.RustProjectedNotification
import si.goat.mobile.core.push.RustPushPlatform
import si.goat.mobile.core.push.RustPushRegistrationOutcome
import si.goat.mobile.core.push.RustPushRegistrationRecord
import si.goat.mobile.core.push.RustRegisterPushInput
import si.goat.mobile.core.push.RustTapRouteOutcome
import si.goat.mobile.features.library.MemoryEntryDraft
import si.goat.mobile.features.library.RustMemoryBucket
import si.goat.mobile.features.library.RustMemoryEntry
import si.goat.mobile.features.library.RustMemoryEntryKind
import si.goat.mobile.features.library.RustMemoryScope
import si.goat.mobile.features.library.RustMemoryStoreHandle
import si.goat.mobile.features.library.RustPendingMemoryMutation
import si.goat.mobile.features.settings.RustAgentVisibilityScope
import si.goat.mobile.features.settings.RustClientPreferences
import si.goat.mobile.features.settings.RustPreferencesStoreBinding
import si.goat.mobile.features.settings.RustSettingsFrameEnvelope
import si.goat.mobile.features.settings.RustSettingsMachineRef
import si.goat.mobile.features.settings.RustSettingsSection
import si.goat.mobile.features.settings.RustSettingsSnapshotEnvelope
import si.goat.mobile.features.settings.RustSettingsSuiteStoreBinding
import si.goat.mobile.features.settings.RustThemePreference
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.RustDeepLinkDispatchOutcome
import si.goat.mobile.navigation.RustDeepLinkRouter
import si.goat.mobile.navigation.RustPendingDeepLink
import si.goat.mobile.navigation.RustWave2ConversationFindHandle
import si.goat.mobile.features.settings.RustNotificationPrivacyMode as SettingsPrivacyMode

/**
 * Direct compile-time UniFFI bindings (zero reflection, 100% R8-safe) for core platform,
 * diagnostics, notifications, memory, preferences, settings suite, deep links, conversation find,
 * and `wire_*` helpers. Catches ONLY [LinkageError] so JVM tests without Android `.so` fall back
 * cleanly while authoritative Rust domain exceptions always propagate.
 */
internal object Wave2DirectCorePlatformUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun redactDiagnosticText(rawText: String): String? =
        try { nativeRedactDiagnosticText(rawText) } catch (_: LinkageError) { null }

    fun createDiagnosticsCollector(maxEntries: Int): RustDiagnosticsCollector? =
        try {
            DirectDiagnosticsCollector(DiagnosticsCollectorHandle.withCapacity(maxEntries.coerceAtLeast(1).toUInt()))
        } catch (_: LinkageError) {
            null
        }

    fun createNotificationCoordinator(coalesceWindowMs: Long): RustNotificationCoordinator? =
        try {
            DirectNotificationCoordinator(
                NotificationCoordinatorHandle.withCoalesceWindowMs(coalesceWindowMs.coerceAtLeast(0L).toULong()),
            )
        } catch (_: LinkageError) {
            null
        }

    fun openMemoryStore(environmentId: String): RustMemoryStoreHandle? =
        try { DirectMemoryStoreHandle(MemoryStoreHandle(environmentId)) } catch (_: LinkageError) { null }

    fun openPreferencesStore(rawJson: String?): RustPreferencesStoreBinding? =
        try {
            val handle = if (rawJson == null) PreferencesStoreHandle() else PreferencesStoreHandle.fromJson(rawJson)
            DirectPreferencesStoreBinding(handle)
        } catch (_: LinkageError) {
            null
        }

    fun openSettingsSuiteStore(): RustSettingsSuiteStoreBinding? =
        try { DirectSettingsSuiteStoreBinding(SettingsSuiteStoreHandle()) } catch (_: LinkageError) { null }

    fun createDeepLinkRouter(maxEntries: Int): RustDeepLinkRouter? =
        try {
            DirectDeepLinkRouter(DeepLinkRouterHandle.withCapacity(maxEntries.coerceAtLeast(1).toUInt()))
        } catch (_: LinkageError) {
            null
        }

    /**
     * Canonicalizes Android RN legacy alias schemes (`goat2-dev://`, `goat2-preview://`) onto the
     * Rust-accepted native scheme names before invoking Rust `parse_deep_link` so every scheme in
     * `GoatDeepLink.schemes` gets full Rust parser & security-blocklist validation.
     */
    internal fun canonicalizeSchemeForRust(rawUrl: String): String {
        val colon = rawUrl.indexOf(':')
        if (colon <= 0) return rawUrl
        val scheme = rawUrl.substring(0, colon)
        return when {
            scheme.equals("goat2-dev", ignoreCase = true) -> "goat2-native-dev" + rawUrl.substring(colon)
            scheme.equals("goat2-preview", ignoreCase = true) -> "goat2-native" + rawUrl.substring(colon)
            else -> rawUrl
        }
    }

    /** Returns `true` if Rust accepted, `false` on authoritative Rust rejection, `null` ONLY on [LinkageError]. */
    fun validateDeepLinkUrl(rawUrl: String): Boolean? =
        try {
            parseDeepLinkUrl(canonicalizeSchemeForRust(rawUrl))
            true
        } catch (_: LinkageError) {
            null
        } catch (_: FfiCorePlatformException) {
            false
        }

    fun createConversationFindHandle(): RustWave2ConversationFindHandle? =
        try { DirectConversationFindHandle(ConversationFindHandle()) } catch (_: LinkageError) { null }

    fun wireRedactDiagnosticsText(text: String): String? =
        try { nativeWireRedactDiagnosticsText(text) } catch (_: LinkageError) { null }

    fun wireRedactDiagnosticsJson(jsonStr: String): String? =
        try { nativeWireRedactDiagnosticsJson(jsonStr) } catch (_: LinkageError) { null }

    fun wireParseHostScopedIdJson(raw: String): String? =
        try { nativeWireParseHostScopedIdJson(raw) } catch (_: LinkageError) { null }

    fun wireClassifyRpcErrorJson(inputJson: String): String? =
        try { nativeWireClassifyRpcErrorJson(inputJson) } catch (_: LinkageError) { null }

    fun wireFormatRelativeTimeJson(iso: String, nowMs: Long): String? =
        try { nativeWireFormatRelativeTimeJson(iso, nowMs) } catch (_: LinkageError) { null }

    fun wireSortPriorityThreadsJson(inputJson: String): String? =
        try { nativeWireSortPriorityThreadsJson(inputJson) } catch (_: LinkageError) { null }

    fun normalizePushPayloadJson(
        platform: RustPushPlatform?,
        payloadJson: String,
    ): RustNormalizedPushNotification? =
        DirectWave19BinaryWsAndPushUniFfi.normalizePushPayloadJson(platform, payloadJson)

    fun normalizePushPayloadMap(
        platform: RustPushPlatform?,
        entries: Map<String, String>,
    ): RustNormalizedPushNotification? =
        DirectWave19BinaryWsAndPushUniFfi.normalizePushPayloadMap(platform, entries)
}

private class DirectDiagnosticsCollector(private val handle: DiagnosticsCollectorHandle) : RustDiagnosticsCollector {
    override fun record(
        timestampMs: Long,
        severity: RustDiagnosticSeverity,
        component: String,
        message: String,
        fields: Map<String, String>,
    ): RustDiagnosticEntry = handle.record(
        timestampMs = timestampMs.coerceAtLeast(0L).toULong(),
        severity = FfiDiagnosticSeverity.valueOf(severity.name),
        component = component,
        message = message,
        fields = fields.map { (k, v) -> FfiDiagnosticField(k, v) },
    ).toDomain()

    override fun recordStartupMetric(phase: String, elapsedMs: Long, recordedAtMs: Long) {
        handle.recordStartupMetric(
            phase = phase,
            elapsedMs = elapsedMs.coerceAtLeast(0L).toULong(),
            recordedAtMs = recordedAtMs.coerceAtLeast(0L).toULong(),
        )
    }

    override fun entries(): List<RustDiagnosticEntry> = handle.entries().map { it.toDomain() }
    override fun droppedCount(): Long = handle.droppedCount().toLong()
    override fun exportSupportBundleJson(appVersion: String, platform: String, exportedAtMs: Long): String =
        handle.exportSupportBundleJson(appVersion, platform, exportedAtMs.coerceAtLeast(0L).toULong())
    override fun clear() = handle.clear()
    override fun close() { runCatching { handle.close() } }

    private fun FfiDiagnosticEntry.toDomain(): RustDiagnosticEntry = RustDiagnosticEntry(
        sequence = sequence.toLong(),
        timestampMs = timestampMs.toLong(),
        severity = RustDiagnosticSeverity.valueOf(severity.name),
        component = component,
        message = message,
        fields = fields.associate { it.key to it.value },
    )
}

private class DirectNotificationCoordinator(
    private val handle: NotificationCoordinatorHandle,
) : RustNotificationCoordinator {
    override fun registerPushToken(input: RustRegisterPushInput): RustPushRegistrationOutcome {
        val res = handle.registerPushToken(
            FfiRegisterPushInput(
                deviceId = input.deviceId,
                bundleId = input.bundleId,
                platform = FfiPushPlatform.valueOf(input.platform.name),
                pushToken = input.pushToken,
                apsEnvironment = input.apsEnvironment,
                appVersion = input.appVersion,
                notificationsEnabled = input.notificationsEnabled,
                updatedAtMs = input.updatedAtMs.coerceAtLeast(0L).toULong(),
            ),
        )
        return RustPushRegistrationOutcome(res.record.toDomain(), res.changed)
    }

    override fun rotatePushToken(
        deviceId: String,
        bundleId: String,
        newPushToken: String,
        updatedAtMs: Long,
    ): RustPushRegistrationRecord =
        handle.rotatePushToken(deviceId, bundleId, newPushToken, updatedAtMs.coerceAtLeast(0L).toULong()).toDomain()

    override fun unregisterPushToken(deviceId: String, bundleId: String): Boolean =
        handle.unregisterPushToken(deviceId, bundleId)

    override fun evaluateIncoming(
        incoming: RustIncomingNotification,
        privacyMode: RustNotificationPrivacyMode,
        nowMs: Long,
    ): RustNotificationDecision {
        val res = handle.evaluateIncoming(
            incoming = FfiIncomingNotification(
                eventId = incoming.eventId,
                source = FfiNotificationSource.valueOf(incoming.source.name),
                category = FfiNotificationCategory.valueOf(incoming.category.name),
                environmentId = incoming.environmentId,
                threadId = incoming.threadId,
                botId = incoming.botId,
                requestId = incoming.requestId,
                rawTitle = incoming.rawTitle,
                rawSubtitle = incoming.rawSubtitle,
                rawBody = incoming.rawBody,
                badgeCount = incoming.badgeCount?.coerceAtLeast(0)?.toUInt(),
            ),
            privacyMode = FfiNotificationPrivacyMode.valueOf(privacyMode.name),
            nowMs = nowMs.coerceAtLeast(0L).toULong(),
        )
        val projected = res.projected?.let { p ->
            RustProjectedNotification(
                eventId = p.eventId,
                category = RustNotificationCategory.valueOf(p.category.name),
                privacyMode = RustNotificationPrivacyMode.valueOf(p.privacyMode.name),
                title = p.title,
                subtitle = p.subtitle,
                body = p.body,
                badgeCount = p.badgeCount?.toInt(),
            )
        }
        return RustNotificationDecision(RustNotificationActionKind.valueOf(res.action.name), projected)
    }

    override fun evaluateDismiss(directive: RustDismissDirective): RustNotificationActionKind {
        val res = handle.evaluateDismiss(
            FfiDismissDirective(
                eventId = directive.eventId,
                environmentId = directive.environmentId,
                threadId = directive.threadId,
                requestId = directive.requestId,
                sequence = directive.sequence.coerceAtLeast(0L).toULong(),
                badgeCount = directive.badgeCount?.coerceAtLeast(0)?.toUInt(),
            ),
        )
        return RustNotificationActionKind.valueOf(res.name)
    }

    override fun routeTapWithCatalog(
        tap: RustNotificationTap,
        knownEnvironmentIds: List<String>,
        catalogReady: Boolean,
    ): RustTapRouteOutcome = when (
        val res = handle.routeTapWithCatalog(
            tap = FfiNotificationTap(
                notificationId = tap.notificationId,
                category = FfiNotificationCategory.valueOf(tap.category.name),
                environmentId = tap.environmentId,
                threadId = tap.threadId,
                botId = tap.botId,
                requestId = tap.requestId,
            ),
            knownEnvironmentIds = knownEnvironmentIds,
            catalogReady = catalogReady,
        )
    ) {
        is FfiTapRouteOutcome.DeferredCatalogNotReady -> RustTapRouteOutcome.DeferredCatalogNotReady
        is FfiTapRouteOutcome.Duplicate -> RustTapRouteOutcome.Duplicate
        is FfiTapRouteOutcome.Routed -> when (val t = res.target) {
            is FfiDeepLinkTarget.Thread -> RustTapRouteOutcome.Routed(t.environmentId, t.threadId, null)
            is FfiDeepLinkTarget.Bot -> RustTapRouteOutcome.Routed(t.environmentId, t.taskId, t.botId)
            is FfiDeepLinkTarget.Approval -> RustTapRouteOutcome.Routed(t.environmentId, t.threadId, null)
            is FfiDeepLinkTarget.Inbox -> RustTapRouteOutcome.Routed(t.environmentId, null, null)
            is FfiDeepLinkTarget.PullRequest -> RustTapRouteOutcome.Routed(t.environmentId, null, null)
            is FfiDeepLinkTarget.Pairing, is FfiDeepLinkTarget.Settings -> RustTapRouteOutcome.Routed(null, null, null)
        }
    }

    override fun resetTransientState() = handle.resetTransientState()

    override fun normalizePushPayloadJson(
        platform: RustPushPlatform?,
        payloadJson: String,
    ): RustNormalizedPushNotification? =
        try {
            val nativePlatform = DirectWave19BinaryWsMappers.toFfiPushPlatform(platform)
            DirectWave19BinaryWsMappers.mapNormalizedPush(handle.normalizePushPayloadJson(nativePlatform, payloadJson))
        } catch (_: LinkageError) {
            null
        } catch (_: FfiNotificationException) {
            null
        }

    override fun normalizePushPayloadMap(
        platform: RustPushPlatform?,
        entries: Map<String, String>,
    ): RustNormalizedPushNotification? =
        try {
            val nativePlatform = DirectWave19BinaryWsMappers.toFfiPushPlatform(platform)
            DirectWave19BinaryWsMappers.mapNormalizedPush(handle.normalizePushPayloadMap(nativePlatform, entries))
        } catch (_: LinkageError) {
            null
        } catch (_: FfiNotificationException) {
            null
        }

    override fun close() { runCatching { handle.close() } }

    private fun FfiPushRegistrationRecord.toDomain(): RustPushRegistrationRecord = RustPushRegistrationRecord(
        deviceId = key.deviceId,
        bundleId = key.bundleId,
        platform = RustPushPlatform.valueOf(platform.name),
        notificationsEnabled = notificationsEnabled,
        updatedAtMs = updatedAtMs.toLong(),
        generation = generation.toLong(),
    )
}

private class DirectMemoryStoreHandle(private val handle: MemoryStoreHandle) : RustMemoryStoreHandle {
    override fun hydrateEntries(entries: List<RustMemoryEntry>, incomplete: Boolean, incompleteReason: String?) {
        handle.hydrateEntries(entries.map { it.toFfi() }, incomplete, incompleteReason)
    }

    override fun upsertRemoteEntry(entry: RustMemoryEntry) = handle.upsertRemoteEntry(entry.toFfi())

    override fun setSearchState(
        bucketFilter: RustMemoryBucket?,
        scope: RustMemoryScope,
        kindFilter: RustMemoryEntryKind?,
        query: String,
    ) {
        handle.setSearchState(
            bucketFilter = bucketFilter?.toFfi(),
            scope = FfiMemoryScope.valueOf(scope.name),
            kindFilter = kindFilter?.let { FfiMemoryEntryKind.valueOf(it.name) },
            query = query,
        )
    }

    override fun listEntries(): List<RustMemoryEntry> = handle.listEntries().map { it.toDomain() }
    override fun knownBotIds(): List<String> = handle.knownBotIds()

    override fun queueEdit(
        entryId: String,
        expectedRevision: String,
        draft: MemoryEntryDraft,
        nowMs: Long,
    ): RustPendingMemoryMutation = handle.queueEdit(
        entryId = entryId,
        expectedRevision = expectedRevision,
        newTitle = draft.title,
        newContent = draft.content,
        newTags = draft.tags,
        nowMs = nowMs.coerceAtLeast(0L).toULong(),
    ).toDomain()

    override fun queueDelete(
        entryId: String,
        expectedRevision: String,
        reason: String?,
        nowMs: Long,
    ): RustPendingMemoryMutation = handle.queueDelete(
        entryId = entryId,
        expectedRevision = expectedRevision,
        reason = reason,
        nowMs = nowMs.coerceAtLeast(0L).toULong(),
    ).toDomain()

    override fun close() { runCatching { handle.close() } }

    private fun RustMemoryBucket.toFfi(): FfiMemoryBucket = when (this) {
        RustMemoryBucket.Shared -> FfiMemoryBucket.Shared
        is RustMemoryBucket.Bot -> FfiMemoryBucket.Bot(botId)
    }

    private fun RustMemoryEntry.toFfi(): FfiMemoryEntry = FfiMemoryEntry(
        entryId = entryId,
        environmentId = environmentId,
        bucket = bucket.toFfi(),
        scope = FfiMemoryScope.valueOf(scope.name),
        kind = FfiMemoryEntryKind.valueOf(kind.name),
        title = title,
        content = content,
        tags = tags,
        revision = revision,
        updatedAtMs = updatedAtMs.coerceAtLeast(0L).toULong(),
        readOnly = readOnly,
    )

    private fun FfiMemoryEntry.toDomain(): RustMemoryEntry = RustMemoryEntry(
        entryId = entryId,
        environmentId = environmentId,
        bucket = when (val b = bucket) {
            is FfiMemoryBucket.Shared -> RustMemoryBucket.Shared
            is FfiMemoryBucket.Bot -> RustMemoryBucket.Bot(b.botId)
        },
        scope = RustMemoryScope.valueOf(scope.name),
        kind = RustMemoryEntryKind.valueOf(kind.name),
        title = title,
        content = content,
        tags = tags,
        revision = revision,
        updatedAtMs = updatedAtMs.toLong(),
        readOnly = readOnly,
    )

    private fun FfiPendingMemoryMutation.toDomain(): RustPendingMemoryMutation = RustPendingMemoryMutation(
        mutationId = mutationId,
        entryId = entryId,
        expectedRevision = expectedRevision,
        queuedAtMs = queuedAtMs.toLong(),
    )
}

private class DirectPreferencesStoreBinding(
    private val handle: PreferencesStoreHandle,
) : RustPreferencesStoreBinding {
    override fun snapshot(): RustClientPreferences = handle.snapshot().toDomain()
    override fun revision(): Long = handle.revision().toLong()
    override fun applyPatchJson(patchJson: String): RustClientPreferences = handle.applyPatchJson(patchJson).toDomain()
    override fun toJson(): String = handle.toJson()
    override fun resetDefaults(): RustClientPreferences = handle.resetDefaults().toDomain()

    private fun FfiClientPreferences.toDomain(): RustClientPreferences = RustClientPreferences(
        theme = RustThemePreference.valueOf(theme.name),
        agentVisibility = RustAgentVisibilityScope.valueOf(agentVisibility.name),
        notificationPrivacy = SettingsPrivacyMode.valueOf(notificationPrivacy.name),
        compactDensity = compactDensity,
        hapticsEnabled = hapticsEnabled,
        activeMachineId = activeMachineId,
        liveActivitiesEnabled = liveActivitiesEnabled,
        syncHostTheme = syncHostTheme,
        locale = locale,
    )
}

private class DirectSettingsSuiteStoreBinding(
    private val handle: SettingsSuiteStoreHandle,
) : RustSettingsSuiteStoreBinding {
    override fun schemaVersion(): Int = handle.schemaVersion()
    override fun listEnvironments(): List<String> = handle.listEnvironments()
    override fun revision(environmentId: String): Long = handle.revision(environmentId)
    override fun removeEnvironment(environmentId: String): Boolean = handle.removeEnvironment(environmentId)

    override fun hydrateSectionJson(
        environmentId: String,
        section: RustSettingsSection,
        payloadJson: String,
    ): RustSettingsSnapshotEnvelope =
        handle.hydrateSectionJson(environmentId, FfiSettingsSection.valueOf(section.name), payloadJson).toDomain()

    override fun mergeNotificationPreferencesJson(
        environmentId: String,
        patchJson: String,
    ): RustSettingsSnapshotEnvelope =
        handle.mergeNotificationPreferencesJson(environmentId, patchJson).toDomain()

    override fun snapshotEnvironmentJson(environmentId: String): RustSettingsSnapshotEnvelope =
        handle.snapshotEnvironmentJson(environmentId).toDomain()

    override fun snapshotSectionJson(
        environmentId: String,
        section: RustSettingsSection,
    ): RustSettingsSnapshotEnvelope =
        handle.snapshotSectionJson(environmentId, FfiSettingsSection.valueOf(section.name)).toDomain()

    override fun buildRotateWebhookToken(reqId: String, clientRequestId: String, scheduledTaskId: String) =
        handle.buildRotateWebhookToken(reqId, clientRequestId, scheduledTaskId).toDomain()

    override fun buildListWebhookDeliveries(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String?) =
        handle.buildListWebhookDeliveries(reqId, clientRequestId, scheduledTaskId, deliveryId).toDomain()

    override fun buildReplayWebhookDelivery(reqId: String, clientRequestId: String, scheduledTaskId: String, deliveryId: String) =
        handle.buildReplayWebhookDelivery(reqId, clientRequestId, scheduledTaskId, deliveryId).toDomain()

    override fun buildTestWebhookTask(reqId: String, clientRequestId: String, scheduledTaskId: String, body: String?) =
        handle.buildTestWebhookTask(reqId, clientRequestId, scheduledTaskId, body).toDomain()

    override fun buildListAppEventCatalog(reqId: String, clientRequestId: String) =
        handle.buildListAppEventCatalog(reqId, clientRequestId).toDomain()

    override fun buildListAppEventAttempts(reqId: String, clientRequestId: String, scheduledTaskId: String) =
        handle.buildListAppEventAttempts(reqId, clientRequestId, scheduledTaskId).toDomain()

    override fun buildTestAppEventTask(reqId: String, clientRequestId: String, scheduledTaskId: String, text: String?) =
        handle.buildTestAppEventTask(reqId, clientRequestId, scheduledTaskId, text).toDomain()

    override fun buildListComputerUseApps(reqId: String, clientRequestId: String, threadId: String, machine: RustSettingsMachineRef?) =
        handle.buildListComputerUseApps(reqId, clientRequestId, threadId, machine?.toFfi()).toDomain()

    override fun buildResumeComputerUse(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?) =
        handle.buildResumeComputerUse(reqId, clientRequestId, machine?.toFfi()).toDomain()

    override fun buildStopComputerUse(reqId: String, clientRequestId: String, reason: String?, machine: RustSettingsMachineRef?) =
        handle.buildStopComputerUse(reqId, clientRequestId, reason, machine?.toFfi()).toDomain()

    override fun buildRevokeComputerUseApp(reqId: String, clientRequestId: String, threadId: String, app: String, machine: RustSettingsMachineRef?) =
        handle.buildRevokeComputerUseApp(reqId, clientRequestId, threadId, app, machine?.toFfi()).toDomain()

    override fun buildComputerUsePermissions(reqId: String, clientRequestId: String, machine: RustSettingsMachineRef?) =
        handle.buildComputerUsePermissions(reqId, clientRequestId, machine?.toFfi()).toDomain()

    override fun buildRescanGlobalSkills(
        reqId: String,
        clientRequestId: String,
        threadId: String?,
        machine: RustSettingsMachineRef?,
        cwd: String?,
        includeBuiltIn: Boolean?,
    ) = handle.buildRescanGlobalSkills(reqId, clientRequestId, threadId, machine?.toFfi(), cwd, includeBuiltIn).toDomain()

    override fun buildListBotNotes(reqId: String, clientRequestId: String, botId: String) =
        handle.buildListBotNotes(reqId, clientRequestId, botId).toDomain()

    override fun buildWriteBotNotes(reqId: String, clientRequestId: String, botId: String, text: String, expectedRevision: String?) =
        handle.buildWriteBotNotes(reqId, clientRequestId, botId, text, expectedRevision).toDomain()

    override fun buildFleetUpdateCheck(reqId: String, clientRequestId: String, includeRuntimes: Boolean?, force: Boolean?, hosts: List<String>?) =
        handle.buildFleetUpdateCheck(reqId, clientRequestId, includeRuntimes, force, hosts).toDomain()

    override fun buildReadAppearance(reqId: String, clientRequestId: String) =
        handle.buildReadAppearance(reqId, clientRequestId).toDomain()

    override fun buildProactiveActionJson(reqId: String, clientRequestId: String, actionJson: String) =
        handle.buildProactiveActionJson(reqId, clientRequestId, actionJson).toDomain()

    private fun RustSettingsMachineRef.toFfi() = FfiSettingsMachineRef(nodeId = nodeId, name = name)
    private fun FfiSettingsSnapshotEnvelope.toDomain() =
        RustSettingsSnapshotEnvelope(schemaVersion, environmentId, revision, payloadJson)
    private fun FfiSettingsFrameEnvelope.toDomain() =
        RustSettingsFrameEnvelope(schemaVersion, frameType, reqId, clientRequestId, frameJson)
}

private class DirectDeepLinkRouter(private val handle: DeepLinkRouterHandle) : RustDeepLinkRouter {
    private val lock = Any()
    private val bufferedRawUrls = ArrayDeque<String>()

    override fun submitUrl(rawUrl: String, receivedAtMs: Long): RustDeepLinkDispatchOutcome {
        val canonical = Wave2DirectCorePlatformUniFfi.canonicalizeSchemeForRust(rawUrl)
        return synchronized(lock) {
            when (val res = handle.submitUrl(canonical, receivedAtMs.coerceAtLeast(0L).toULong())) {
                is FfiDispatchOutcome.Immediate -> RustDeepLinkDispatchOutcome.Immediate(
                    RustPendingDeepLink(rawUrl, res.navigation.receivedAtMs.toLong()),
                )
                is FfiDispatchOutcome.Buffered -> {
                    val count = res.pendingCount.toInt()
                    bufferedRawUrls.addLast(rawUrl)
                    while (bufferedRawUrls.size > count) bufferedRawUrls.removeFirst()
                    RustDeepLinkDispatchOutcome.Buffered(count)
                }
                is FfiDispatchOutcome.Deduplicated -> RustDeepLinkDispatchOutcome.Deduplicated(res.pendingCount.toInt())
            }
        }
    }

    override fun markReady(): List<RustPendingDeepLink> = synchronized(lock) {
        val items = handle.markReady()
        val preserved = bufferedRawUrls.toList()
        bufferedRawUrls.clear()
        items.mapIndexed { idx, item ->
            val url = preserved.getOrNull(idx) ?: reconstructUrl(item.target)
            RustPendingDeepLink(url, item.receivedAtMs.toLong())
        }
    }

    override fun markNotReady() = synchronized(lock) { handle.markNotReady() }
    override fun isReady(): Boolean = handle.isReady()
    override fun pendingCount(): Int = handle.pendingCount().toInt()
    override fun clear() = synchronized(lock) {
        bufferedRawUrls.clear()
        handle.clear()
    }
    override fun close() { runCatching { handle.close() } }

    private fun enc(v: String): String = URLEncoder.encode(v, Charsets.UTF_8.name()).replace("+", "%20")

    private fun appendQuery(base: String, params: List<Pair<String, String?>>): String {
        val encoded = params.mapNotNull { (k, v) -> v?.takeIf { it.isNotBlank() }?.let { "$k=${enc(it)}" } }
        return if (encoded.isEmpty()) base else "$base?${encoded.joinToString("&")}"
    }

    private fun reconstructUrl(target: FfiDeepLinkTarget): String {
        val s = GoatDeepLink.appScheme
        return when (target) {
            is FfiDeepLinkTarget.Thread -> appendQuery(
                "$s://threads/${enc(target.environmentId)}/${enc(target.threadId)}",
                listOf("messageId" to target.messageId),
            )
            is FfiDeepLinkTarget.Bot -> appendQuery(
                "$s://bot",
                listOf("botId" to target.botId, "rosterEnvironmentId" to target.environmentId, "taskId" to target.taskId),
            )
            is FfiDeepLinkTarget.Inbox -> appendQuery(
                "$s://inbox",
                listOf("environmentId" to target.environmentId, "filter" to target.filter),
            )
            is FfiDeepLinkTarget.Pairing -> appendQuery(
                "$s://pair",
                listOf("pen" to target.inviteCode, "relay" to target.relayHint),
            )
            is FfiDeepLinkTarget.Approval -> {
                val base = target.threadId?.takeIf { it.isNotBlank() }?.let {
                    "$s://threads/${enc(target.environmentId)}/${enc(it)}"
                } ?: "$s://inbox"
                appendQuery(base, listOf("requestId" to target.requestId, "environmentId" to target.environmentId))
            }
            is FfiDeepLinkTarget.PullRequest -> {
                val repoParts = target.repository.split('/', limit = 2)
                val projectSeg = if (repoParts.size == 2) enc(repoParts[0]) else "_"
                val repoSeg = if (repoParts.size == 2) enc(repoParts[1]) else enc(target.repository)
                appendQuery(
                    "$s://pull-requests/${enc(target.environmentId)}/$projectSeg/$repoSeg/${target.number}",
                    listOf("host" to target.host),
                )
            }
            is FfiDeepLinkTarget.Settings ->
                target.section?.takeIf { it.isNotBlank() }?.let { "$s://settings/${enc(it)}" } ?: "$s://settings"
        }
    }
}

private class DirectConversationFindHandle(
    private val handle: ConversationFindHandle,
) : RustWave2ConversationFindHandle {
    override fun schemaVersion(): Int = handle.schemaVersion()
    override fun beginHistorySearchJson(requestEnvelopeJson: String, immediate: Boolean): String =
        handle.beginHistorySearchJson(requestEnvelopeJson, immediate)
    override fun applyHistorySearchResponseJson(generation: Long, rawHostJson: String, filterEnvelopeJson: String?): String =
        handle.applyHistorySearchResponseJson(generation, rawHostJson, filterEnvelopeJson)
    override fun applyHistorySearchErrorJson(generation: Long, message: String, cancelled: Boolean): String =
        handle.applyHistorySearchErrorJson(generation, message, cancelled)
    override fun cancelHistorySearch(): Long = handle.cancelHistorySearch()
    override fun historyStateJson(): String = handle.historyStateJson()
    override fun beginFindInThreadJson(requestEnvelopeJson: String): String =
        handle.beginFindInThreadJson(requestEnvelopeJson)
    override fun applyFindInThreadResponseJson(generation: Long, rawHostJson: String): String =
        handle.applyFindInThreadResponseJson(generation, rawHostJson)
    override fun applyFindInThreadErrorJson(generation: Long, message: String, cancelled: Boolean): String =
        handle.applyFindInThreadErrorJson(generation, message, cancelled)
    override fun cancelFindInThread(): Long = handle.cancelFindInThread()
    override fun extractSnippetJson(text: String, query: String, radiusUtf16: Int): String =
        handle.extractSnippetJson(text, query, radiusUtf16)
    override fun findUtf16HighlightsJson(text: String, query: String): String =
        handle.findUtf16HighlightsJson(text, query)
    override fun parseIso8601TimestampMs(iso: String): Long? = handle.parseIso8601TimestampMs(iso)
    override fun close() { runCatching { handle.close() } }
}

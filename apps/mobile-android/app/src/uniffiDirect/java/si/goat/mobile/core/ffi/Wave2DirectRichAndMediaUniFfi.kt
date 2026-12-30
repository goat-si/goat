package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.ArtifactStoreHandle
import expo.modules.goatpenrs.core.BotSessionStoreHandle
import expo.modules.goatpenrs.core.FfiArtifactCacheLimits
import expo.modules.goatpenrs.core.FfiArtifactEnvelope
import expo.modules.goatpenrs.core.FfiArtifactWireFrame
import expo.modules.goatpenrs.core.FfiLiveVoiceEnvelope as NativeLiveVoiceEnvelope
import expo.modules.goatpenrs.core.FfiLiveVoiceException
import expo.modules.goatpenrs.core.FfiUsageQueueEnvelope
import expo.modules.goatpenrs.core.FfiWireFrameBuildResult
import expo.modules.goatpenrs.core.LiveVoiceSessionHandle
import expo.modules.goatpenrs.core.UsageAndQueueOpsHandle
import expo.modules.goatpenrs.core.artifactDefaultCacheLimits as nativeArtifactDefaultCacheLimits
import expo.modules.goatpenrs.core.artifactResolveExportSpec as nativeArtifactResolveExportSpec
import expo.modules.goatpenrs.core.artifactValidateWireFrame as nativeArtifactValidateWireFrame
import expo.modules.goatpenrs.core.richBuildLiveHtmlDocumentJson as nativeRichBuildLiveHtmlDocumentJson
import expo.modules.goatpenrs.core.richBuildLiveHtmlScriptJson as nativeRichBuildLiveHtmlScriptJson
import expo.modules.goatpenrs.core.richExtractSegmentsJson as nativeRichExtractSegmentsJson
import expo.modules.goatpenrs.core.richNavigationDecisionJson as nativeRichNavigationDecisionJson
import expo.modules.goatpenrs.core.richParseChartJson as nativeRichParseChartJson
import expo.modules.goatpenrs.core.richRouteFenceJson as nativeRichRouteFenceJson
import expo.modules.goatpenrs.core.richValidateGenuiCardJson as nativeRichValidateGenuiCardJson
import expo.modules.goatpenrs.core.usageCalculateResetCountdown as nativeUsageCalculateResetCountdown
import expo.modules.goatpenrs.core.usageNormalizeProviderKind as nativeUsageNormalizeProviderKind
import expo.modules.goatpenrs.core.usageQueueSchemaVersion as nativeUsageQueueSchemaVersion
import expo.modules.goatpenrs.core.usageSanitizeWidgetDeepLink as nativeUsageSanitizeWidgetDeepLink
import si.goat.mobile.features.artifacts.RustArtifactCacheLimits
import si.goat.mobile.features.artifacts.RustArtifactEnvelope
import si.goat.mobile.features.artifacts.RustArtifactExportSpec
import si.goat.mobile.features.artifacts.RustArtifactWireFrame
import si.goat.mobile.features.artifacts.RustWave2ArtifactStoreHandle
import si.goat.mobile.features.bots.FfiBotSessionEnvelope
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.richcontent.RustWave2RichContentBindings
import si.goat.mobile.features.usage.RustUsageQueueEnvelope
import si.goat.mobile.features.usage.RustUsageResetCountdown
import si.goat.mobile.features.usage.RustWave2UsageAndQueueOpsHandle
import si.goat.mobile.features.usage.RustWireFrameBuildResult
import si.goat.mobile.features.voice.live.FfiLiveVoiceEnvelope
import si.goat.mobile.features.voice.live.RustLiveVoiceError
import si.goat.mobile.features.voice.live.RustLiveVoiceState
import si.goat.mobile.features.voice.live.RustWave2LiveVoiceAdapter

/**
 * Direct compile-time UniFFI bindings (zero reflection, 100% R8-safe) for Wave-2 Rich Content
 * (`rich_*_json`), Artifacts (`ArtifactStoreHandle`), Bot Session (`BotSessionStoreHandle`),
 * Usage & Queue Ops (`UsageAndQueueOpsHandle`), and Live Voice (`LiveVoiceSessionHandle`).
 */
internal object Wave2DirectRichAndMediaUniFfi {
    private val nativeLoaded: Boolean by lazy {
        try {
            nativeUsageQueueSchemaVersion()
            true
        } catch (_: LinkageError) {
            false
        }
    }

    fun isNativeRichContentBound(): Boolean = nativeLoaded

    val richContentBindings: RustWave2RichContentBindings = object : RustWave2RichContentBindings {
        override fun richExtractSegmentsJson(markdown: String): String =
            nativeRichExtractSegmentsJson(markdown)

        override fun richRouteFenceJson(
            info: String?,
            isClosed: Boolean,
            mathEnabled: Boolean,
            genUiBudgeted: Boolean,
        ): String = nativeRichRouteFenceJson(info, isClosed, mathEnabled, genUiBudgeted)

        override fun richValidateGenuiCardJson(raw: String, streaming: Boolean): String =
            nativeRichValidateGenuiCardJson(raw, streaming)

        override fun richBuildLiveHtmlDocumentJson(fragment: String, optionsJson: String): String =
            nativeRichBuildLiveHtmlDocumentJson(fragment, optionsJson)

        override fun richBuildLiveHtmlScriptJson(fragment: String, optionsJson: String): String =
            nativeRichBuildLiveHtmlScriptJson(fragment, optionsJson)

        override fun richNavigationDecisionJson(inputJson: String): String =
            nativeRichNavigationDecisionJson(inputJson)

        override fun richParseChartJson(raw: String, streaming: Boolean): String =
            nativeRichParseChartJson(raw, streaming)
    }

    fun artifactDefaultCacheLimits(): RustArtifactCacheLimits? =
        try {
            val l = nativeArtifactDefaultCacheLimits()
            RustArtifactCacheLimits(l.maxDetailsPerEnv, l.maxTextsPerEnv, l.maxTextBytes, l.maxTotalTextBytesPerEnv)
        } catch (_: LinkageError) {
            null
        }

    fun createArtifactStore(limits: RustArtifactCacheLimits): RustWave2ArtifactStoreHandle? =
        try {
            val nativeLimits = FfiArtifactCacheLimits(
                maxDetailsPerEnv = limits.maxDetailsPerEnv,
                maxTextsPerEnv = limits.maxTextsPerEnv,
                maxTextBytes = limits.maxTextBytes,
                maxTotalTextBytesPerEnv = limits.maxTotalTextBytesPerEnv,
            )
            DirectArtifactStoreHandle(ArtifactStoreHandle.withLimits(nativeLimits))
        } catch (_: LinkageError) {
            null
        }

    fun artifactResolveExportSpec(title: String, kind: String): RustArtifactExportSpec? =
        try {
            val s = nativeArtifactResolveExportSpec(title, kind)
            RustArtifactExportSpec(s.filename, s.extension, s.mimeType, s.language, s.viewerMode)
        } catch (_: LinkageError) {
            null
        }

    fun artifactValidateWireFrame(frameJson: String, phoneOnly: Boolean): RustArtifactWireFrame? =
        try {
            nativeArtifactValidateWireFrame(frameJson, phoneOnly).toDomain()
        } catch (_: LinkageError) {
            null
        }

    fun createBotSessionStore(): RustWave2BotSessionAdapter = DirectBotSessionAdapter(BotSessionStoreHandle())

    fun usageQueueSchemaVersion(): Int? =
        try { nativeUsageQueueSchemaVersion() } catch (_: LinkageError) { null }

    fun createUsageAndQueueOpsHandle(): RustWave2UsageAndQueueOpsHandle? =
        try { DirectUsageAndQueueOpsHandle(UsageAndQueueOpsHandle()) } catch (_: LinkageError) { null }

    /** Distinguishes `LinkageError` (returns `null`) from Rust returning `null` (wrapped in [Result]). */
    fun usageNormalizeProviderKind(raw: String): Pair<Boolean, String?> =
        try {
            true to nativeUsageNormalizeProviderKind(raw)
        } catch (_: LinkageError) {
            false to null
        }

    fun usageCalculateResetCountdown(
        resetsAtRfc3339: String?,
        resetsAtEpochMs: Long?,
        nowEpochMs: Long,
        observedAtEpochMs: Long?,
        windowDurationMins: Int?,
    ): RustUsageResetCountdown? =
        try {
            val c = nativeUsageCalculateResetCountdown(
                resetsAtRfc3339,
                resetsAtEpochMs,
                nowEpochMs,
                observedAtEpochMs,
                windowDurationMins,
            )
            RustUsageResetCountdown(c.delayMs, c.isExpired, c.durationLabel, c.quotaResetSuffix, c.evenPaceRemainingPct)
        } catch (_: LinkageError) {
            null
        }

    fun usageSanitizeWidgetDeepLink(url: String): String? =
        try { nativeUsageSanitizeWidgetDeepLink(url) } catch (_: LinkageError) { null }

    fun createLiveVoiceSession(environmentId: String): RustWave2LiveVoiceAdapter? =
        try { DirectLiveVoiceAdapter(LiveVoiceSessionHandle(environmentId)) } catch (_: LinkageError) { null }
}

private fun FfiArtifactEnvelope.toDomain() = RustArtifactEnvelope(schemaVersion, epoch, payloadJson)
private fun FfiArtifactWireFrame.toDomain() =
    RustArtifactWireFrame(schemaVersion, method, clientRequestId, payloadJson, phoneAllowed, requiredScope)

private class DirectArtifactStoreHandle(private val handle: ArtifactStoreHandle) : RustWave2ArtifactStoreHandle {
    override fun epochForEnvironment(environmentId: String): Long = handle.epochForEnvironment(environmentId)

    override fun applyArtifactChangedEvent(environmentId: String, eventJson: String, nowMs: Long): RustArtifactEnvelope =
        handle.applyArtifactChangedEvent(environmentId, eventJson, nowMs).toDomain()

    override fun applyListSnapshotJson(
        environmentId: String,
        recordsJson: String,
        complete: Boolean,
        nowMs: Long,
    ): RustArtifactEnvelope = handle.applyListSnapshotJson(environmentId, recordsJson, complete, nowMs).toDomain()

    override fun applyDetailSnapshotJson(environmentId: String, detailJson: String, nowMs: Long): RustArtifactEnvelope =
        handle.applyDetailSnapshotJson(environmentId, detailJson, nowMs).toDomain()

    override fun putText(
        environmentId: String,
        artifactId: String,
        versionId: String,
        contentSha256: String,
        text: String,
        nowMs: Long,
    ): Boolean = handle.putText(environmentId, artifactId, versionId, contentSha256, text, nowMs)

    override fun getTextEnvelope(
        environmentId: String,
        artifactId: String,
        versionId: String,
        contentSha256: String,
    ): RustArtifactEnvelope? = handle.getTextEnvelope(environmentId, artifactId, versionId, contentSha256)?.toDomain()

    override fun removeArtifact(environmentId: String, artifactId: String): Long =
        handle.removeArtifact(environmentId, artifactId)

    override fun clearEnvironment(environmentId: String): Long = handle.clearEnvironment(environmentId)

    override fun buildSubscribeArtifactsFrame(subId: String): RustArtifactWireFrame =
        handle.buildSubscribeArtifactsFrame(subId).toDomain()

    override fun buildCreateFrame(reqId: String, clientRequestId: String, paramsJson: String): RustArtifactWireFrame =
        handle.buildCreateFrame(reqId, clientRequestId, paramsJson).toDomain()

    override fun buildUpdateFrame(
        environmentId: String,
        reqId: String,
        clientRequestId: String,
        paramsJson: String,
    ): RustArtifactWireFrame = handle.buildUpdateFrame(environmentId, reqId, clientRequestId, paramsJson).toDomain()

    override fun buildPromoteFrame(reqId: String, clientRequestId: String, paramsJson: String): RustArtifactWireFrame =
        handle.buildPromoteFrame(reqId, clientRequestId, paramsJson).toDomain()

    override fun close() { runCatching { handle.close() } }
}

private class DirectBotSessionAdapter(private val handle: BotSessionStoreHandle) : RustWave2BotSessionAdapter {
    override fun schemaVersion(): Int = handle.schemaVersion()

    override fun hydrateHotShellBotsJson(scopeKey: String, payloadJson: String, nowMs: Long): FfiBotSessionEnvelope =
        handle.hydrateHotShellBotsJson(scopeKey, payloadJson, nowMs).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun setHostStateJson(payloadJson: String): FfiBotSessionEnvelope =
        handle.setHostStateJson(payloadJson).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun ingestHostFrameJson(environmentId: String, rawFrameJson: String, nowMs: Long): FfiBotSessionEnvelope {
        if (!RustWave2BotSessionAdapter.shouldForwardFrameToBotSession(rawFrameJson)) {
            return RustWave2BotSessionAdapter.skippedFrameEnvelope(rawFrameJson)
        }
        return handle.ingestHostFrameJson(environmentId, rawFrameJson, nowMs)
            .let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }
    }

    override fun applyBotChatTabResponseJson(environmentId: String, rawResponseJson: String, nowMs: Long): FfiBotSessionEnvelope =
        handle.applyBotChatTabResponseJson(environmentId, rawResponseJson, nowMs).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun ingestRoutinesJson(environmentId: String, rawJson: String): FfiBotSessionEnvelope =
        handle.ingestRoutinesJson(environmentId, rawJson).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun ingestThreadPageJson(environmentId: String, threadId: String, rawPageJson: String, canOperate: Boolean): FfiBotSessionEnvelope =
        handle.ingestThreadPageJson(environmentId, threadId, rawPageJson, canOperate).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun selectChatTab(environmentId: String, botId: String, threadId: String): FfiBotSessionEnvelope =
        handle.selectChatTab(environmentId, botId, threadId).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun isBotsSyncing(scopeKey: String): Boolean = handle.isBotsSyncing(scopeKey)

    override fun projectRoster(scopeKey: String, nowMs: Long): FfiBotSessionEnvelope =
        handle.projectRoster(scopeKey, nowMs).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun projectRosterView(requestJson: String, nowMs: Long): FfiBotSessionEnvelope =
        handle.projectRosterView(requestJson, nowMs).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun changeRosterPin(requestJson: String, key: String, pinned: Boolean, nowMs: Long): FfiBotSessionEnvelope =
        handle.changeRosterPin(requestJson, key, pinned, nowMs).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun listBotRooms(requestJson: String, nowMs: Long): FfiBotSessionEnvelope =
        handle.listBotRooms(requestJson, nowMs).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun close() = handle.close()

    override fun projectBotSession(environmentId: String, botId: String): FfiBotSessionEnvelope =
        handle.projectBotSession(environmentId, botId).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun projectRoutines(environmentId: String, botId: String?): FfiBotSessionEnvelope =
        handle.projectRoutines(environmentId, botId).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun projectApprovals(environmentId: String, threadId: String): FfiBotSessionEnvelope =
        handle.projectApprovals(environmentId, threadId).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }

    override fun buildClientFrameJson(requestJson: String): FfiBotSessionEnvelope =
        handle.buildClientFrameJson(requestJson).let { FfiBotSessionEnvelope(it.schemaVersion, it.payloadJson) }
}

private class DirectUsageAndQueueOpsHandle(
    private val handle: UsageAndQueueOpsHandle,
) : RustWave2UsageAndQueueOpsHandle {
    override fun schemaVersion(): Int = handle.schemaVersion()
    override fun trackedEnvironmentCount(): Int = handle.trackedEnvironmentCount()

    override fun recordEnvironmentUsageJson(
        environmentId: String,
        label: String,
        rawLedgerJson: String,
        sinceDay: String,
        untilDay: String,
        nowEpochMs: Long,
        fallbackLimitsJson: String?,
    ): RustUsageQueueEnvelope = handle.recordEnvironmentUsageJson(
        environmentId, label, rawLedgerJson, sinceDay, untilDay, nowEpochMs, fallbackLimitsJson,
    ).toDomain()

    override fun removeEnvironmentUsage(environmentId: String): Boolean = handle.removeEnvironmentUsage(environmentId)

    override fun fleetUsageSummaryJson(fleetOverviewJson: String?, nowEpochMs: Long): RustUsageQueueEnvelope =
        handle.fleetUsageSummaryJson(fleetOverviewJson, nowEpochMs).toDomain()

    override fun widgetSummaryJson(
        nowEpochMs: Long,
        deepLinkUrl: String,
        maxWindowsPerProvider: Int,
        includeAccountBreakdown: Boolean,
        tzOffsetMinutes: Int?,
    ): RustUsageQueueEnvelope = handle.widgetSummaryJson(
        nowEpochMs, deepLinkUrl, maxWindowsPerProvider, includeAccountBreakdown, tzOffsetMinutes,
    ).toDomain()

    override fun buildClientFrameJson(frameType: String, paramsJson: String): RustWireFrameBuildResult =
        handle.buildClientFrameJson(frameType, paramsJson).toDomain()

    override fun close() { runCatching { handle.close() } }

    private fun FfiUsageQueueEnvelope.toDomain() = RustUsageQueueEnvelope(schemaVersion, kind, payloadJson)
    private fun FfiWireFrameBuildResult.toDomain() = RustWireFrameBuildResult(schemaVersion, frameType, frameJson)
}

private class DirectLiveVoiceAdapter(private val handle: LiveVoiceSessionHandle) : RustWave2LiveVoiceAdapter {
    private inline fun <T> mapErr(block: () -> T): T = try {
        block()
    } catch (e: FfiLiveVoiceException.InvalidInput) {
        throw RustLiveVoiceError.InvalidInput(e.field, e.reason)
    } catch (e: FfiLiveVoiceException.AuthRejected) {
        throw RustLiveVoiceError.AuthRejected(e.code, e.reason)
    } catch (e: FfiLiveVoiceException.InvalidTransition) {
        throw RustLiveVoiceError.InvalidTransition(e.from, e.event, e.reason)
    } catch (e: FfiLiveVoiceException.ProtocolException) {
        throw RustLiveVoiceError.ProtocolError(e.code, e.reason)
    } catch (e: FfiLiveVoiceException.Serialization) {
        throw RustLiveVoiceError.ProtocolError("serialization", e.reason)
    } catch (e: FfiLiveVoiceException.Poisoned) {
        throw RustLiveVoiceError.ProtocolError("poisoned", e.message ?: "poisoned")
    }

    private fun NativeLiveVoiceEnvelope.toDomain() =
        FfiLiveVoiceEnvelope(schemaVersion, revision, RustLiveVoiceState.valueOf(state.name), payloadJson)

    override fun schemaVersion(): Int = handle.schemaVersion()
    override fun state(): RustLiveVoiceState = mapErr { RustLiveVoiceState.valueOf(handle.state().name) }
    override fun revision(): Long = mapErr { handle.revision() }
    override fun snapshotJson(): FfiLiveVoiceEnvelope = mapErr { handle.snapshotJson().toDomain() }
    override fun byokProviderCatalogJson(): FfiLiveVoiceEnvelope = mapErr { handle.byokProviderCatalogJson().toDomain() }
    override fun validateByokKeyJson(provider: String, rawApiKey: String): FfiLiveVoiceEnvelope =
        mapErr { handle.validateByokKeyJson(provider, rawApiKey).toDomain() }
    override fun validateProviderUrlJson(provider: String, url: String): FfiLiveVoiceEnvelope =
        mapErr { handle.validateProviderUrlJson(provider, url).toDomain() }
    override fun buildByokRequestJson(requestJson: String): FfiLiveVoiceEnvelope =
        mapErr { handle.buildByokRequestJson(requestJson).toDomain() }
    override fun buildVoiceHttpRequestJson(requestJson: String): FfiLiveVoiceEnvelope =
        mapErr { handle.buildVoiceHttpRequestJson(requestJson).toDomain() }
    override fun parseVoiceHttpResponseJson(kind: String, statusCode: Int, bodyJson: String): FfiLiveVoiceEnvelope =
        mapErr { handle.parseVoiceHttpResponseJson(kind, statusCode, bodyJson).toDomain() }
    override fun dispatchEventJson(eventJson: String): FfiLiveVoiceEnvelope =
        mapErr { handle.dispatchEventJson(eventJson).toDomain() }
    override fun triggerBargeIn(reason: String?): FfiLiveVoiceEnvelope =
        mapErr { handle.triggerBargeIn(reason).toDomain() }
    override fun onAppBackgrounded(): FfiLiveVoiceEnvelope = mapErr { handle.onAppBackgrounded().toDomain() }
    override fun onAppInactive(): FfiLiveVoiceEnvelope = mapErr { handle.onAppInactive().toDomain() }
    override fun ingestServerFrame(rawJson: String, nowMs: Long): FfiLiveVoiceEnvelope =
        mapErr { handle.ingestServerFrame(rawJson, nowMs).toDomain() }
    override fun setMuted(muted: Boolean): FfiLiveVoiceEnvelope = mapErr { handle.setMuted(muted).toDomain() }
    override fun endSession(reason: String?): FfiLiveVoiceEnvelope = mapErr { handle.endSession(reason).toDomain() }
}

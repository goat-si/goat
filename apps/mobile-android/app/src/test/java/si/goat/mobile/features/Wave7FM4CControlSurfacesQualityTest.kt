package si.goat.mobile.features

import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.isActive
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.core.NotificationPrivacyMode
import si.goat.mobile.features.diagnostics.DiagnosticsBundleSnapshot
import si.goat.mobile.features.diagnostics.DiagnosticsHealthLevel
import si.goat.mobile.features.diagnostics.DiagnosticsLoadState
import si.goat.mobile.features.diagnostics.DiagnosticsLogEntry
import si.goat.mobile.features.diagnostics.DiagnosticsRedactor
import si.goat.mobile.features.diagnostics.DiagnosticsRuntimeInfo
import si.goat.mobile.features.diagnostics.DiagnosticsService
import si.goat.mobile.features.diagnostics.DiagnosticsStorageBreakdown
import si.goat.mobile.features.diagnostics.DiagnosticsViewModel
import si.goat.mobile.features.diagnostics.PreviewDiagnosticsService
import si.goat.mobile.features.diagnostics.RedactedDiagnosticsExport
import si.goat.mobile.features.fleetcontrol.FleetAgentStatus
import si.goat.mobile.features.fleetcontrol.FleetControlViewModel
import si.goat.mobile.features.fleetcontrol.PendingFleetConfirmation
import si.goat.mobile.features.fleetcontrol.PreviewFleetControlService
import si.goat.mobile.features.settings.FailClosedM4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.settings.M4CCallbackSlot
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.M4CViewModelHolder
import si.goat.mobile.features.settings.PendingSettingsConfirmation
import si.goat.mobile.features.settings.PreviewSettingsService
import si.goat.mobile.features.settings.SettingsService
import si.goat.mobile.features.settings.SettingsSnapshot
import si.goat.mobile.features.settings.SettingsViewModel

/**
 * Wave 7F-Android quality, security, privacy, lifecycle, and Recessed Precision (PHIL-01..07)
 * regression tests for M4-C Control Surfaces:
 * Settings, Machines, FleetControl, Notifications, and Diagnostics.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave7FM4CControlSurfacesQualityTest {

    // -------------------------------------------------------------------------
    // P0-1 & P1-02: DiagnosticsRedactor scrubbing, JSON validity & idempotence
    // -------------------------------------------------------------------------

    @Test
    fun p0_1_redactsJsonQueryAndTextCodePairCodeSigSignatureKeySecretTokenPasswordCookie() {
        val raw = """
            {"code":"847291","pair_code":"PAIR-SNAKE-77","pairCode":"PAIR-CAMEL-88","sig":"deadbeefsig1","signature":"cafebabesig2","key":"raw_json_key_1","secret":"raw_json_secret_1","token":"raw_json_token_1","password":"my\"escaped\"pass","cookie":"sid=json_cookie_1; pref=dark"}
            {"code": 918273, "pair_code": 445566, "pairCode": 778899}
            https://host.goat.si/pair?code=QCODE123&pair_code=QPAIR_SNAKE&pairCode=QPAIR_CAMEL&sig=QSIG99&signature=QSIGNATURE88&key=QKEY77&secret=QSEC66&token=QTOK55&password=QPASS44&cookie=QCOOK33&safe=visible
            encoded=https%3A%2F%2Fhost.goat.si%2Fcb%3Fpair_code%3DENC_PAIR_1%26pairCode%3DENC_PAIR_2%26code%3DENC_CODE_3%26sig%3DENC_SIG_4%26signature%3DENC_SIGNATURE_5%26key%3DENC_KEY_6
            text_line code: TXTCODE99 pair_code=TXTPAIR1 pairCode: TXTPAIR2 sig=TXTSIG3 signature: TXTSIGNATURE4 key=TXTKEY5
        """.trimIndent()

        val result = DiagnosticsRedactor.safeRedactedExport(raw)
        assertTrue("Expected redaction to succeed cleanly", result is M4CResult.Success)
        val redacted = (result as M4CResult.Success).value
        assertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))

        val leaked = listOf(
            "847291",
            "PAIR-SNAKE-77",
            "PAIR-CAMEL-88",
            "deadbeefsig1",
            "cafebabesig2",
            "raw_json_key_1",
            "raw_json_secret_1",
            "raw_json_token_1",
            "escaped",
            "json_cookie_1",
            "918273",
            "445566",
            "778899",
            "QCODE123",
            "QPAIR_SNAKE",
            "QPAIR_CAMEL",
            "QSIG99",
            "QSIGNATURE88",
            "QKEY77",
            "QSEC66",
            "QTOK55",
            "QPASS44",
            "QCOOK33",
            "ENC_PAIR_1",
            "ENC_PAIR_2",
            "ENC_CODE_3",
            "ENC_SIG_4",
            "ENC_SIGNATURE_5",
            "ENC_KEY_6",
            "TXTCODE99",
            "TXTPAIR1",
            "TXTPAIR2",
            "TXTSIG3",
            "TXTSIGNATURE4",
            "TXTKEY5",
        )
        for (secret in leaked) {
            assertFalse("P0-1 leak: '$secret' survived redaction in:\n$redacted", redacted.contains(secret))
        }
        assertTrue(redacted.contains("safe=visible"))
        // Idempotence: redacting an already-redacted payload must be a no-op
        assertEquals("Redaction must be strictly idempotent", redacted, DiagnosticsRedactor.redact(redacted))
    }

    @Test
    fun p1_02_redactorPreservesValidJsonIdempotenceAndOrdinaryDiagnosticsProse() {
        // Numeric JSON fields must be replaced with valid quoted JSON strings
        assertEquals(
            """{"code": "[REDACTED]", "status": "ok"}""",
            DiagnosticsRedactor.redact("""{"code": 200, "status": "ok"}"""),
        )
        // Re-redacting [REDACTED] must never append extra brackets
        val once = DiagnosticsRedactor.redact("session=raw_secret_123")
        assertEquals("session=[REDACTED]", once)
        assertEquals("session=[REDACTED]", DiagnosticsRedactor.redact(once))
        assertEquals("session=[REDACTED]", DiagnosticsRedactor.redact(DiagnosticsRedactor.redact(once)))

        // Ordinary diagnostic prose and unrelated compound JSON keys must be preserved
        assertEquals("Basic connectivity check", DiagnosticsRedactor.redact("Basic connectivity check"))
        assertFalse(DiagnosticsRedactor.containsResidualSecret("Basic connectivity check"))
        assertEquals("""{"statusCode":"OK"}""", DiagnosticsRedactor.redact("""{"statusCode":"OK"}"""))

        // Prefixing [REDACTED] onto a real secret must NOT bypass redaction
        assertEquals("session=[REDACTED]", DiagnosticsRedactor.redact("session=[REDACTED]leaked_suffix"))
    }

    @Test
    fun p0_1_redactsSingleTokenUrlUserinfoNonBearerAuthorizationAndVendorTokens() {
        val raw = """
            https://single_token_userinfo_999@relay.goat.si/ws
            wss://raw_ws_cred_888@100.84.12.5:8443/stream
            https://alice:two_part_pass@relay.goat.si/api
            Authorization: Basic dXNlcjpzZWNyZXQ=
            Authorization: Token raw_token_header_12345
            Authorization: Digest username="jun", realm="goat", nonce="nonce_abc123", response="digest_hash_deadbeef"
            Authorization: ApiKey raw_apikey_header_67890
            Proxy-Authorization: Token proxy_tok_secret_777
            {"Authorization": "Token json_token_auth_555", "Proxy-Authorization": "Digest username=\"u\", response=\"json_digest_999\""}
            tailscale=tskey-auth-k9876543210CNTRL-abcdef1234567890
            gemini=AIzaSyD9876543210abcdefghIJKLmnop123456
            openai=sk-proj-OpenAiSecretKey1234567890
            anthropic=sk-ant-api03-AnthropicSecret1234567890
            github=ghp_GitHubSecretToken1234567890
            goat=goat_sk_live_GoatSecretToken123456
        """.trimIndent()

        assertTrue(DiagnosticsRedactor.containsResidualSecret("https://rawtok@relay.goat.si/ws"))
        assertTrue(DiagnosticsRedactor.containsResidualSecret("Authorization: Token raw_tok_12345"))
        assertTrue(DiagnosticsRedactor.containsResidualSecret("Authorization: ApiKey raw_key_12345"))
        assertTrue(DiagnosticsRedactor.containsResidualSecret("Authorization: Digest username=\"u\", response=\"abc\""))
        assertTrue(DiagnosticsRedactor.containsResidualSecret("tskey-auth-k9876543210CNTRL-abcdef1234567890"))
        assertTrue(DiagnosticsRedactor.containsResidualSecret("AIzaSyD9876543210abcdefghIJKLmnop123456"))
        assertTrue(DiagnosticsRedactor.containsResidualSecret("goat_sk_live_GoatSecretToken123456"))

        val result = DiagnosticsRedactor.safeRedactedExport(raw)
        assertTrue("Expected redaction to succeed cleanly", result is M4CResult.Success)
        val redacted = (result as M4CResult.Success).value
        assertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))
        assertEquals("Redaction must be idempotent on auth/token vectors", redacted, DiagnosticsRedactor.redact(redacted))

        val leaked = listOf(
            "single_token_userinfo_999",
            "raw_ws_cred_888",
            "two_part_pass",
            "dXNlcjpzZWNyZXQ=",
            "raw_token_header_12345",
            "nonce_abc123",
            "digest_hash_deadbeef",
            "raw_apikey_header_67890",
            "proxy_tok_secret_777",
            "json_token_auth_555",
            "json_digest_999",
            "tskey-auth-k9876543210CNTRL-abcdef1234567890",
            "AIzaSyD9876543210abcdefghIJKLmnop123456",
            "sk-proj-OpenAiSecretKey1234567890",
            "sk-ant-api03-AnthropicSecret1234567890",
            "ghp_GitHubSecretToken1234567890",
            "goat_sk_live_GoatSecretToken123456",
        )
        for (secret in leaked) {
            assertFalse("P0-1 leak: '$secret' survived redaction in:\n$redacted", redacted.contains(secret))
        }
    }

    // -------------------------------------------------------------------------
    // P0-3 & P1-01 & P1-05: Export sanitization, storage/id redaction, refresh race
    // -------------------------------------------------------------------------

    @Test
    fun p0_3_redactedDiagnosticsExportSanitizesFilenameAndRedactsPayloadOnConstruction() {
        val export = RedactedDiagnosticsExport(
            filename = "../../evil/goat-tskey-auth-k1234567890-secret.txt",
            payload = "Authorization: Token raw_payload_secret_123\nhttps://raw_user_tok@host/ws",
        )

        assertEquals(export.safeFilename, export.filename)
        assertFalse("Filename leaked path traversal", export.filename.contains(".."))
        assertFalse("Filename leaked slash", export.filename.contains("/"))
        assertFalse("Filename leaked raw token", export.filename.contains("tskey-auth-k1234567890-secret"))
        assertFalse("Payload leaked Authorization token", export.payload.contains("raw_payload_secret_123"))
        assertFalse("Payload leaked URL userinfo", export.payload.contains("raw_user_tok"))
        assertFalse("toString leaked payload", export.toString().contains("[REDACTED]"))
    }

    @Test
    fun p1_01_sanitizesStorageMetadataAndLogIdentifiersAndFailsClosedOnClipboardError() =
        runTest(UnconfinedTestDispatcher()) {
            val log = DiagnosticsLogEntry.redacted(
                id = "log-ghp_RawSecretLogId12345",
                timestampLabel = "04:00",
                subsystem = "net",
                level = DiagnosticsHealthLevel.HEALTHY,
                rawMessage = "ok",
            )
            assertFalse("Log id must be sanitized", log.id.contains("ghp_RawSecretLogId12345"))
            assertFalse("Log toString must omit id", log.toString().contains("id="))

            val snapshot = DiagnosticsBundleSnapshot(
                runtime = DiagnosticsRuntimeInfo("2.0", "1", "preview", "release", "si.goat", "LAN", "ok"),
                connectionHealth = DiagnosticsHealthLevel.HEALTHY,
                activeRouteKind = ConnectionRouteKind.DIRECT_LAN,
                activeLatencyMillis = 5,
                cutoverPhaseLabel = "ok",
                storage = DiagnosticsStorageBreakdown(
                    volatileRenderCacheBytes = 1024L,
                    volatileMediaThumbnailBytes = 0L,
                    volatileOfflineThreadsBytes = 0L,
                    durableMetadataCount = 1,
                    pairedMachineCredentialsCount = 1,
                    lastClearedLabel = "cleared with token=secret_clear_99",
                ),
                recentLogs = listOf(log),
                generatedAtLabel = "now",
            ).sanitized()
            assertFalse(snapshot.storage.lastClearedLabel.orEmpty().contains("secret_clear_99"))

            val vm = DiagnosticsViewModel(
                service = PreviewDiagnosticsService(),
                scope = backgroundScope,
                copyToClipboard = { throw IllegalStateException("Clipboard unavailable token=clip_secret_123") },
            )
            vm.load()
            vm.copyRedactedBundle()
            assertNull("Must not claim copied when clipboard throws", vm.uiState.value.statusBannerMessage)
            assertNotNull(vm.uiState.value.actionErrorMessage)
            assertFalse(vm.uiState.value.actionErrorMessage.orEmpty().contains("clip_secret_123"))
        }

    @Test
    fun p1_05_refreshDuringCacheClearNeverSticksDiagnosticsInLoadingState() =
        runTest(UnconfinedTestDispatcher()) {
            val clearDeferred = CompletableDeferred<M4CResult<DiagnosticsStorageBreakdown>>()
            val refreshDeferred = CompletableDeferred<M4CResult<DiagnosticsBundleSnapshot>>()
            val baseService = PreviewDiagnosticsService()
            var loadCount = 0

            val controlledService = object : DiagnosticsService {
                override suspend fun loadDiagnostics(): M4CResult<DiagnosticsBundleSnapshot> {
                    loadCount++
                    return if (loadCount == 1) baseService.loadDiagnostics() else refreshDeferred.await()
                }

                override suspend fun buildRedactedExport(): M4CResult<RedactedDiagnosticsExport> =
                    baseService.buildRedactedExport()

                override suspend fun clearVolatileCache(): M4CResult<DiagnosticsStorageBreakdown> =
                    clearDeferred.await()
            }

            val vm = DiagnosticsViewModel(service = controlledService, scope = backgroundScope)
            vm.load()
            assertTrue(vm.uiState.value.loadState is DiagnosticsLoadState.Loaded)

            vm.requestClearVolatileCacheConfirmation()
            vm.confirmClearVolatileCache()
            // Trigger refresh while cache clear is still in flight
            vm.load()
            assertTrue(vm.uiState.value.loadState is DiagnosticsLoadState.Loading)

            // Complete cache clear first; state must recover to Loaded (never stuck in Loading)
            clearDeferred.complete(
                M4CResult.Success(
                    DiagnosticsStorageBreakdown(
                        volatileRenderCacheBytes = 0L,
                        volatileMediaThumbnailBytes = 0L,
                        volatileOfflineThreadsBytes = 0L,
                        durableMetadataCount = 14,
                        pairedMachineCredentialsCount = 4,
                        lastClearedLabel = "Just now token=leak_clear_77",
                    ),
                ),
            )
            assertTrue(
                "Cache clear completion must restore Loaded state instead of sticking in Loading",
                vm.uiState.value.loadState is DiagnosticsLoadState.Loaded,
            )
            assertEquals(0L, vm.uiState.value.snapshot?.storage?.totalVolatileBytes)
            assertFalse(vm.uiState.value.snapshot?.storage?.lastClearedLabel.orEmpty().contains("leak_clear_77"))

            // Late refresh response must not clobber the cleared state
            refreshDeferred.complete(baseService.loadDiagnostics())
            assertEquals(0L, vm.uiState.value.snapshot?.storage?.totalVolatileBytes)
        }

    @Test
    fun p0_3_diagnosticsViewModelRedactsErrorMessagesContainingCredentials() =
        runTest(UnconfinedTestDispatcher()) {
            val service = PreviewDiagnosticsService().apply {
                forcedError = M4CServiceError.RpcFailure(
                    "HTTP 401 for https://secret_err_tok@relay.goat.si/ws?api_key=err_key_999",
                )
            }
            val vm = DiagnosticsViewModel(service = service, scope = backgroundScope)
            vm.load()

            val failed = vm.uiState.value.loadState as? DiagnosticsLoadState.Failed
            assertNotNull(failed)
            assertFalse(failed!!.message.contains("secret_err_tok"))
            assertFalse(failed.message.contains("err_key_999"))
        }

    // -------------------------------------------------------------------------
    // P0-4 & P1-04: Protected Apps confirmation + biometric gate + race guard
    // -------------------------------------------------------------------------

    @Test
    fun p0_4_unshieldingProtectedAppRequiresConfirmationAndBiometricGateFailClosed() =
        runTest(UnconfinedTestDispatcher()) {
            val service = PreviewSettingsService()
            val deniedVm = SettingsViewModel(
                service = service,
                scope = backgroundScope,
                biometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
            )
            deniedVm.load()
            assertTrue(
                deniedVm.uiState.value.snapshot?.protectedApps
                    ?.first { it.id == "app-1password" }?.isProtected == true,
            )

            // Step 1: requesting unshield opens confirmation dialog and does NOT unshield immediately
            deniedVm.requestProtectedAppToggle("app-1password")
            val pending = deniedVm.uiState.value.pendingConfirmation
            assertTrue(
                "Expected UnshieldProtectedApp confirmation before unshielding 1Password",
                pending is PendingSettingsConfirmation.UnshieldProtectedApp,
            )
            assertTrue(
                deniedVm.uiState.value.snapshot?.protectedApps
                    ?.first { it.id == "app-1password" }?.isProtected == true,
            )

            // Step 2: cancelling keeps app protected
            deniedVm.cancelConfirmation()
            assertNull(deniedVm.uiState.value.pendingConfirmation)
            assertTrue(
                deniedVm.uiState.value.snapshot?.protectedApps
                    ?.first { it.id == "app-1password" }?.isProtected == true,
            )

            // Step 3: confirming with unavailable/denied biometric fails closed
            deniedVm.requestProtectedAppToggle("app-1password")
            deniedVm.confirmUnshieldProtectedApp()
            assertNull(deniedVm.uiState.value.pendingConfirmation)
            assertTrue(
                "1Password must remain protected when biometric verification fails closed",
                deniedVm.uiState.value.snapshot?.protectedApps
                    ?.first { it.id == "app-1password" }?.isProtected == true,
            )
            assertNotNull(deniedVm.uiState.value.actionErrorMessage)

            // Legacy direct toggleProtectedApp also fails closed without biometrics
            @Suppress("DEPRECATION")
            deniedVm.toggleProtectedApp("app-banking")
            assertTrue(
                "Mercury Banking must remain protected when biometric authorizer rejects",
                deniedVm.uiState.value.snapshot?.protectedApps
                    ?.first { it.id == "app-banking" }?.isProtected == true,
            )

            // Step 4: confirming with authorized biometric succeeds and can be reversed cleanly
            var authPromptCount = 0
            val authVm = SettingsViewModel(
                service = service,
                scope = backgroundScope,
                biometricAuthorizer = M4CBiometricAuthorizer {
                    authPromptCount++
                    M4CBiometricOutcome.Authorized
                },
            )
            authVm.load()
            authVm.requestProtectedAppToggle("app-1password")
            assertTrue(authVm.uiState.value.pendingConfirmation is PendingSettingsConfirmation.UnshieldProtectedApp)
            authVm.confirmPendingAction()
            assertEquals(1, authPromptCount)
            assertFalse(
                authVm.uiState.value.snapshot?.protectedApps
                    ?.first { it.id == "app-1password" }?.isProtected == true,
            )

            // Re-shielding (increasing protection) applies directly without friction
            authVm.requestProtectedAppToggle("app-1password")
            assertNull(authVm.uiState.value.pendingConfirmation)
            assertTrue(
                authVm.uiState.value.snapshot?.protectedApps
                    ?.first { it.id == "app-1password" }?.isProtected == true,
            )
        }

    @Test
    fun p1_04_settingsViewModelSerializesConcurrentWritesWithoutStaleStateOrDroppedCallbacks() =
        runTest(UnconfinedTestDispatcher()) {
            val backing = PreviewSettingsService()
            val shieldGate = CompletableDeferred<Unit>()
            val appearanceGate = CompletableDeferred<Unit>()

            val service = object : SettingsService {
                override suspend fun loadSettings() = backing.loadSettings()
                override suspend fun updateAppearance(preference: AppThemeMode): M4CResult<SettingsSnapshot> {
                    appearanceGate.await()
                    return backing.updateAppearance(preference)
                }
                override suspend fun updateNotificationPrivacy(mode: NotificationPrivacyMode) =
                    backing.updateNotificationPrivacy(mode)
                override suspend fun setPushNotificationsEnabled(enabled: Boolean) =
                    backing.setPushNotificationsEnabled(enabled)
                override suspend fun setQuietHoursEnabled(enabled: Boolean) =
                    backing.setQuietHoursEnabled(enabled)
                override suspend fun setShowAgentCursor(enabled: Boolean) =
                    backing.setShowAgentCursor(enabled)
                override suspend fun setRequireBiometricLock(enabled: Boolean) =
                    backing.setRequireBiometricLock(enabled)
                override suspend fun setProtectedAppEnabled(appId: String, isProtected: Boolean): M4CResult<SettingsSnapshot> {
                    if (appId == "app-messages" && isProtected) {
                        shieldGate.await()
                    }
                    return backing.setProtectedAppEnabled(appId, isProtected)
                }
                override suspend fun signOut() = backing.signOut()
                override suspend fun signBackIn() = backing.signBackIn()
            }

            val vm = SettingsViewModel(service = service, scope = backgroundScope)
            vm.load()

            // Repro 1 (exact Round 2 failure): delayed re-shield followed by push=false must keep both in sync
            vm.requestProtectedAppToggle("app-messages")
            assertTrue(vm.uiState.value.isMutating)
            vm.setPushNotificationsEnabled(false)
            shieldGate.complete(Unit)

            assertFalse("Busy flag must clear after serialized writes finish", vm.uiState.value.isMutating)
            assertEquals(
                "UI protected state must match authoritative service state after serialized writes",
                true,
                vm.uiState.value.snapshot?.protectedApps?.first { it.id == "app-messages" }?.isProtected,
            )
            assertEquals(
                "Subsequent push mutation must also be reflected in UI",
                false,
                vm.uiState.value.snapshot?.pushNotificationsEnabled,
            )

            // Repro 2: delayed updateAppearance followed by push=true must deliver onApplied and preserve both writes
            val appliedModes = mutableListOf<AppThemeMode>()
            vm.updateAppearance(AppThemeMode.DARK) { appliedModes += it }
            vm.setPushNotificationsEnabled(true)
            appearanceGate.complete(Unit)

            assertFalse(vm.uiState.value.isMutating)
            assertEquals(listOf(AppThemeMode.DARK), appliedModes)
            assertEquals(AppThemeMode.DARK, vm.uiState.value.snapshot?.appearance)
            assertEquals(true, vm.uiState.value.snapshot?.pushNotificationsEnabled)
        }

    // -------------------------------------------------------------------------
    // P0-4: FleetControl Run Now & Active Agent Drain confirmations
    // -------------------------------------------------------------------------

    @Test
    fun p0_4_fleetControlRequiresExplicitConfirmationForRunNowAndActiveAgentPause() =
        runTest(UnconfinedTestDispatcher()) {
            val service = PreviewFleetControlService()
            val vm = FleetControlViewModel(service = service, scope = backgroundScope)
            vm.load()

            vm.requestTriggerRoutineNowConfirmation("rtn-ci-digest")
            val runPending = vm.uiState.value.pendingConfirmation
            assertTrue(
                "Expected TriggerRoutineNow confirmation before triggering routine",
                runPending is PendingFleetConfirmation.TriggerRoutineNow,
            )
            assertEquals(
                "Passed (0 blockers)",
                vm.uiState.value.snapshot?.routines?.first { it.id == "rtn-ci-digest" }?.lastOutcomeLabel,
            )

            vm.cancelConfirmation()
            assertNull(vm.uiState.value.pendingConfirmation)
            assertEquals(
                "Passed (0 blockers)",
                vm.uiState.value.snapshot?.routines?.first { it.id == "rtn-ci-digest" }?.lastOutcomeLabel,
            )

            vm.requestTriggerRoutineNowConfirmation("rtn-ci-digest")
            vm.confirmPendingAction()
            assertNull(vm.uiState.value.pendingConfirmation)
            assertEquals(
                "Triggered manually · Running",
                vm.uiState.value.snapshot?.routines?.first { it.id == "rtn-ci-digest" }?.lastOutcomeLabel,
            )

            vm.requestTriggerRoutineNowConfirmation("rtn-device-soak")
            assertNull(vm.uiState.value.pendingConfirmation)
            assertTrue(vm.uiState.value.actionErrorMessage?.contains("Resume") == true)

            vm.requestAgentPauseToggle("bot-goat-lead")
            assertTrue(
                "Expected PauseActiveAgent confirmation before draining active agent",
                vm.uiState.value.pendingConfirmation is PendingFleetConfirmation.PauseActiveAgent,
            )
            assertEquals(
                FleetAgentStatus.RUNNING,
                vm.uiState.value.snapshot?.agents?.first { it.id == "bot-goat-lead" }?.status,
            )

            vm.confirmPendingAction()
            assertEquals(
                FleetAgentStatus.PAUSED,
                vm.uiState.value.snapshot?.agents?.first { it.id == "bot-goat-lead" }?.status,
            )

            vm.requestAgentPauseToggle("bot-goat-lead")
            assertNull(vm.uiState.value.pendingConfirmation)
            assertEquals(
                FleetAgentStatus.RUNNING,
                vm.uiState.value.snapshot?.agents?.first { it.id == "bot-goat-lead" }?.status,
            )
        }

    // -------------------------------------------------------------------------
    // P1-03: Retained ViewModel lifecycle & callback slot rebinding on rotation
    // -------------------------------------------------------------------------

    @Test
    fun p1_03_m4cViewModelHolderRetainsCancelsOnClearAndRebindsCallbackSlotsAcrossRotation() {
        val store = ViewModelStore()
        val holder = ViewModelProvider(
            store,
            object : ViewModelProvider.Factory {
                @Suppress("UNCHECKED_CAST")
                override fun <T : androidx.lifecycle.ViewModel> create(modelClass: Class<T>): T =
                    M4CViewModelHolder() as T
            },
        )["m4c:test", M4CViewModelHolder::class.java]

        val serviceA = PreviewSettingsService()
        var scopeA: CoroutineScope? = null
        val vm1 = holder.getOrCreate(serviceA) { scope ->
            scopeA = scope
            SettingsViewModel(service = serviceA, scope = scope)
        }
        val vm2 = holder.getOrCreate(serviceA) { scope ->
            SettingsViewModel(service = serviceA, scope = scope)
        }
        assertSame("Retained holder must preserve ViewModel across configuration changes", vm1, vm2)
        assertTrue(scopeA!!.isActive)

        // Token-matched callback slot rebinding simulates Activity rotation without leaking old composition
        val slot = holder.slot<String>("cb")
        val token1 = slot.bind("composition-1")
        assertEquals("composition-1", slot.get())
        val token2 = slot.bind("composition-2")
        assertEquals("composition-2", slot.get())
        // Stale composition 1 disposing after composition 2 bound must NOT clobber composition 2
        slot.unbind(token1)
        assertEquals("composition-2", slot.get())
        slot.unbind(token2)
        assertNull(slot.get())

        // Service replacement cancels previous scope
        val serviceB = PreviewSettingsService()
        var scopeB: CoroutineScope? = null
        val vm3 = holder.getOrCreate(serviceB) { scope ->
            scopeB = scope
            SettingsViewModel(service = serviceB, scope = scope)
        }
        assertFalse("New service binding must create a fresh ViewModel", vm1 === vm3)
        assertFalse("Old scope must be cancelled on service replacement", scopeA!!.isActive)
        assertTrue(scopeB!!.isActive)

        // Clearing ViewModelStore cancels active scope and clears all callback slots
        slot.bind("active")
        store.clear()
        assertFalse("ViewModelStore.clear() must cancel retained CoroutineScope", scopeB!!.isActive)
        assertNull("ViewModelStore.clear() must clear retained callback slots", slot.get())
    }

    // -------------------------------------------------------------------------
    // P1-01..P1-06: Recessed Precision (PHIL-01..07), >=12sp floor, A11y invariants
    // -------------------------------------------------------------------------

    @Test
    fun p1_m4cSourceInvariantsEnforceRecessedPrecisionPhil01To07And12SpFloor() {
        val featureRoot = resolveFeatureRoot()
        val ownedDirs = listOf("settings", "machines", "fleetcontrol", "notifications", "diagnostics")
        val kotlinFiles = ownedDirs.flatMap { dir ->
            File(featureRoot, dir).listFiles { f -> f.isFile && f.extension == "kt" }?.toList().orEmpty()
        }
        assertTrue("Expected M4-C Kotlin sources under $featureRoot", kotlinFiles.size >= 25)

        val subFloorSpRegex = Regex("""\b([0-9]|10|11)\.sp\b""")

        for (file in kotlinFiles) {
            val content = file.readText()
            assertFalse(
                "${file.name} still contains stale #181818 reference",
                content.contains("#181818") || content.contains("0xFF181818"),
            )
            assertFalse(
                "${file.name} uses MaterialTheme.typography.labelSmall (11.sp sub-floor violation)",
                content.contains("typography.labelSmall"),
            )
            assertFalse(
                "${file.name} uses GoatSemanticBadge (11.sp sub-floor & pill-soup violation)",
                content.contains("GoatSemanticBadge"),
            )
            assertFalse(
                "${file.name} uses OutlinedButton inside bordered cards (PHIL-01 nested border violation)",
                content.contains("OutlinedButton"),
            )
            assertFalse(
                "${file.name} contains sub-12sp font literal",
                subFloorSpRegex.containsMatchIn(content),
            )
        }

        // SettingsComponents copy must match Wave 7B Recessed Precision dark well (#0B0B0D)
        val settingsComponents = File(featureRoot, "settings/SettingsComponents.kt").readText()
        assertTrue(
            "SettingsComponents.kt must reference Recessed Precision #0B0B0D",
            settingsComponents.contains("#0B0B0D"),
        )

        // UI screens must exclusively invoke confirmation-gated request APIs, never legacy direct methods
        val settingsScreen = File(featureRoot, "settings/SettingsScreen.kt").readText()
        assertFalse("SettingsScreen must not bypass confirmation via toggleProtectedApp", settingsScreen.contains("toggleProtectedApp"))
        assertTrue("SettingsScreen must call requestProtectedAppToggle", settingsScreen.contains("requestProtectedAppToggle"))

        val fleetScreen = File(featureRoot, "fleetcontrol/FleetControlScreen.kt").readText()
        assertFalse("FleetControlScreen must not bypass confirmation via triggerRoutineNow", fleetScreen.contains("triggerRoutineNow"))
        assertFalse("FleetControlScreen must not bypass confirmation via toggleAgentPaused", fleetScreen.contains("toggleAgentPaused"))
        assertTrue(fleetScreen.contains("requestTriggerRoutineNowConfirmation"))
        assertTrue(fleetScreen.contains("requestAgentPauseToggle"))

        // DiagnosticsComponents must never expose raw bundle.filename
        val diagComponents = File(featureRoot, "diagnostics/DiagnosticsComponents.kt").readText()
        assertFalse(
            "DiagnosticsComponents.kt must display bundle.safeFilename, never raw bundle.filename",
            diagComponents.contains("bundle.filename"),
        )
        assertTrue(
            "DiagnosticsComponents.kt must display bundle.safeFilename",
            diagComponents.contains("bundle.safeFilename"),
        )

        // MachinesScreen must render overview metrics before the machine list (PHIL-07)
        val machinesScreen = File(featureRoot, "machines/MachinesScreen.kt").readText()
        val overviewIdx = machinesScreen.indexOf("MachinesOverviewMetricsCard")
        val listIdx = machinesScreen.indexOf("MachineHostCard")
        assertTrue("MachinesScreen.kt must include MachinesOverviewMetricsCard (PHIL-07)", overviewIdx > 0)
        assertTrue("MachinesOverviewMetricsCard must precede MachineHostCard list (PHIL-07)", overviewIdx < listIdx)

        // Selected machine card must use single tonal fill without Active badge or checkmark (PHIL-01)
        val machinesComponents = File(featureRoot, "machines/MachinesComponents.kt").readText()
        assertFalse(
            "MachinesComponents.kt must not render an 'Active' pill badge on selected machine (PHIL-01)",
            machinesComponents.contains("label = \"Active\""),
        )

        // All 5 state files must annotate UI state & snapshots with @Immutable for Compose stability
        val stateFiles = listOf(
            "settings/SettingsState.kt",
            "machines/MachinesState.kt",
            "fleetcontrol/FleetControlState.kt",
            "notifications/NotificationsState.kt",
            "diagnostics/DiagnosticsState.kt",
        )
        for (rel in stateFiles) {
            val text = File(featureRoot, rel).readText()
            assertTrue("$rel must annotate state models with @Immutable", text.contains("@Immutable"))
        }

        // All 5 screens must use retained ViewModel holder + TalkBack heading semantics
        val screenFiles = listOf(
            "settings/SettingsScreen.kt",
            "machines/MachinesScreen.kt",
            "fleetcontrol/FleetControlScreen.kt",
            "notifications/NotificationsScreen.kt",
            "diagnostics/DiagnosticsScreen.kt",
        )
        for (rel in screenFiles) {
            val text = File(featureRoot, rel).readText()
            assertTrue("$rel must use rememberM4CRetainedViewModel", text.contains("rememberM4CRetainedViewModel"))
            assertTrue("$rel must expose TalkBack heading() semantics", text.contains("heading()"))
        }
    }

    private fun resolveFeatureRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile/features"),
            File("app/src/main/java/si/goat/mobile/features"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/features"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate M4-C features directory from ${File(".").absolutePath}")
    }
}

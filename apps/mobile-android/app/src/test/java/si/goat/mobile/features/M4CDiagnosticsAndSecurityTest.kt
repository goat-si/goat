package si.goat.mobile.features

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.diagnostics.DiagnosticsRedactor
import si.goat.mobile.features.diagnostics.DiagnosticsViewModel
import si.goat.mobile.features.diagnostics.PreviewDiagnosticsService
import si.goat.mobile.features.settings.M4CCutoverGateProvider
import si.goat.mobile.features.settings.M4CCutoverGateStatus
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceContainer
import si.goat.mobile.features.settings.M4CServiceError

@OptIn(ExperimentalCoroutinesApi::class)
class M4CDiagnosticsAndSecurityTest {

    @Test
    fun diagnosticsRedactorScrubsTokensCookiesJwtsQueryParamsAndPrivateKeys() {
        val rawInput = """
            Authorization: Bearer ghp_SuperSecretToken1234567890
            Cookie: session_id=abc123secretcookie; theme=dark
            Set-Cookie: sid=live_cookie_value_999; HttpOnly
            {"access_token": "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJqdW4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c", "api_key": "sk-live-secret-9876543210abcdef", "pairing_code": "PAIR-998877"}
            url=https://relay.goat.si/ws?token=query_secret_xyz&route=pen_relay
            -----BEGIN PRIVATE KEY-----
            MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtestsecret
            -----END PRIVATE KEY-----
            safe_route=Direct LAN latency_ms=8
        """.trimIndent()

        val result = DiagnosticsRedactor.safeRedactedExport(rawInput)
        assertTrue(result is M4CResult.Success)
        val redacted = (result as M4CResult.Success).value
        assertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))

        val forbiddenSubstrings = listOf(
            "ghp_SuperSecretToken1234567890",
            "abc123secretcookie",
            "live_cookie_value_999",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "sk-live-secret-9876543210abcdef",
            "PAIR-998877",
            "query_secret_xyz",
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtestsecret",
        )
        for (secret in forbiddenSubstrings) {
            assertFalse("Raw secret leaked into diagnostics export: $secret", redacted.contains(secret))
        }
        assertTrue(redacted.contains("[REDACTED]"))
        assertTrue(redacted.contains("[REDACTED_PRIVATE_KEY]"))
        assertTrue(redacted.contains("safe_route=Direct LAN latency_ms=8"))
    }

    @Test
    fun diagnosticsViewModelExportsRedactedBundleAndClearsVolatileCacheWithConfirmation() =
        runTest(UnconfinedTestDispatcher()) {
            var copiedText = ""
            val service = PreviewDiagnosticsService()
            val vm = DiagnosticsViewModel(
                service = service,
                scope = backgroundScope,
                copyToClipboard = { copiedText = it },
            )

            vm.load()
            assertTrue((vm.uiState.value.snapshot?.storage?.totalVolatileBytes ?: 0L) > 0L)
            assertEquals(4, vm.uiState.value.snapshot?.storage?.pairedMachineCredentialsCount)

            vm.uiState.value.snapshot?.recentLogs?.forEach { entry ->
                assertFalse(entry.message.contains("secret_live_token_abc123456"))
                assertFalse(entry.message.contains("raw_cookie_xyz987"))
                assertFalse(entry.message.contains("super_secret_query_token"))
            }

            vm.copyRedactedBundle()
            assertTrue(copiedText.isNotEmpty())
            assertFalse(copiedText.contains("secret_live_token_abc123456"))
            assertFalse(copiedText.contains("raw_cookie_xyz987"))
            assertFalse(copiedText.contains("super_secret_query_token"))
            assertTrue(copiedText.contains("[REDACTED]"))

            var exportedFilename: String? = null
            vm.exportRedactedBundle { exportedFilename = it.filename }
            assertEquals("goat2-diagnostics-redacted-6448.txt", exportedFilename)
            assertFalse(DiagnosticsRedactor.containsResidualSecret(vm.uiState.value.lastExportedBundle?.payload.orEmpty()))

            vm.requestClearVolatileCacheConfirmation()
            assertNotNull(vm.uiState.value.pendingConfirmation)
            vm.cancelConfirmation()
            assertNull(vm.uiState.value.pendingConfirmation)
            assertTrue((vm.uiState.value.snapshot?.storage?.totalVolatileBytes ?: 0L) > 0L)

            vm.requestClearVolatileCacheConfirmation()
            vm.confirmClearVolatileCache()
            assertEquals(0L, vm.uiState.value.snapshot?.storage?.totalVolatileBytes)
            assertEquals(4, vm.uiState.value.snapshot?.storage?.pairedMachineCredentialsCount)
            assertEquals(14, vm.uiState.value.snapshot?.storage?.durableMetadataCount)
        }

    @Test
    fun cutoverGatedContainerBlocksAllFiveServicesUntilAllowed() =
        runTest(UnconfinedTestDispatcher()) {
            var unlocked = false
            val gate = M4CCutoverGateProvider { operation ->
                if (unlocked) {
                    M4CCutoverGateStatus.Allowed
                } else {
                    M4CCutoverGateStatus.Blocked("Keychain cutover pending before $operation.")
                }
            }
            val gated = M4CServiceContainer.preview().cutoverGated(gate)

            assertTrue((gated.settings.loadSettings() as? M4CResult.Failure)?.error is M4CServiceError.CutoverBlocked)
            assertTrue((gated.machines.loadMachines() as? M4CResult.Failure)?.error is M4CServiceError.CutoverBlocked)
            assertTrue((gated.fleetControl.loadFleetSnapshot() as? M4CResult.Failure)?.error is M4CServiceError.CutoverBlocked)
            assertTrue((gated.notifications.loadNotifications() as? M4CResult.Failure)?.error is M4CServiceError.CutoverBlocked)
            assertTrue((gated.diagnostics.buildRedactedExport() as? M4CResult.Failure)?.error is M4CServiceError.CutoverBlocked)

            unlocked = true
            assertTrue(gated.settings.loadSettings() is M4CResult.Success)
            assertTrue(gated.machines.loadMachines() is M4CResult.Success)
            assertTrue(gated.fleetControl.loadFleetSnapshot() is M4CResult.Success)
            assertTrue(gated.notifications.loadNotifications() is M4CResult.Success)
            val diag = gated.diagnostics.buildRedactedExport()
            assertTrue(diag is M4CResult.Success)
            assertFalse(DiagnosticsRedactor.containsResidualSecret((diag as M4CResult.Success).value.payload))
        }

    @Test
    fun unconfiguredM4CServicesFailClosedHonestly() =
        runTest(UnconfinedTestDispatcher()) {
            val unconfigured = M4CServiceContainer.unconfigured()
            val settingsErr = (unconfigured.settings.loadSettings() as? M4CResult.Failure)?.error
            val diagErr = (unconfigured.diagnostics.clearVolatileCache() as? M4CResult.Failure)?.error
            assertTrue(settingsErr is M4CServiceError.CoreBindingNotAttached)
            assertTrue(diagErr is M4CServiceError.CoreBindingNotAttached)
        }
}

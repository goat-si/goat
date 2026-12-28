package si.goat.mobile.features.settings.agentapprovals

import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.bot.SettingsConnectorGrant
import si.goat.mobile.features.settings.SettingsHostSection
import si.goat.mobile.features.settings.SettingsHub
import si.goat.mobile.features.settings.SettingsHubInputs
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSearch
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteRoutes
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSurfaceVisibility
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.neededSections
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.preview.SettingsSuiteFixtures

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AgentApprovalsTest {
    private val now = 1_798_513_200_000L

    @Test
    fun matchesSharedRustGoldenFixture() {
        val fixtureFile = listOf(
            File("../../../crates/goat2-client-core/tests/fixtures/agent-approvals.json"),
            File("../../crates/goat2-client-core/tests/fixtures/agent-approvals.json"),
            File("../crates/goat2-client-core/tests/fixtures/agent-approvals.json"),
            File("crates/goat2-client-core/tests/fixtures/agent-approvals.json"),
        ).firstOrNull(File::exists)
        assertNotNull("shared golden fixture must exist", fixtureFile)
        val root = JSONObject(fixtureFile!!.readText())

        val approvalCases = root.getJSONArray("approvals")
        for (i in 0 until approvalCases.length()) {
            val case = approvalCases.getJSONObject(i)
            val name = case.getString("name")
            val input = case.getJSONObject("input")
            val projected = projectFixtureInput(input)
            val expect = case.getJSONObject("expect")
            assertEquals(name, expect.getInt("waitingCount"), projected.waitingCount)
            assertEquals(name, expect.getBoolean("isEmptyActive"), projected.isEmptyActive)
            assertEquals(name, expect.getBoolean("isRemoteReadOnly"), projected.isRemoteReadOnly)
            assertEquals(name, expect.getJSONArray("activeLeases").length(), projected.activeLeases.size)
            assertEquals(name, expect.getJSONArray("standing").length(), projected.standing.size)
            assertEquals(name, expect.getJSONArray("receipts").length(), projected.receipts.size)

            val expectedLeases = expect.getJSONArray("activeLeases")
            for (j in 0 until expectedLeases.length()) {
                val e = expectedLeases.getJSONObject(j)
                val actual = projected.activeLeases[j]
                assertEquals(name, e.getString("leaseId"), actual.leaseId)
                assertEquals(name, e.getString("compactTimeLeft"), actual.compactTimeLeft)
                assertEquals(name, e.getString("riskClass"), actual.riskClass.code)
                assertEquals(name, e.getBoolean("canRevoke"), actual.canRevoke)
            }
            val expectedStanding = expect.getJSONArray("standing")
            for (j in 0 until expectedStanding.length()) {
                val e = expectedStanding.getJSONObject(j)
                val actual = projected.standing[j]
                assertEquals(name, e.getString("grantId"), actual.grantId)
                assertEquals(name, e.getString("app"), actual.app)
                assertEquals(name, e.getString("revokeKind"), actual.revokeKind.wire)
                assertEquals(name, e.getBoolean("canRevoke"), actual.canRevoke)
            }
            val expectedReceipts = expect.getJSONArray("receipts")
            for (j in 0 until expectedReceipts.length()) {
                val e = expectedReceipts.getJSONObject(j)
                val actual = projected.receipts[j]
                assertEquals(name, e.getString("receiptId"), actual.receiptId)
                assertEquals(name, e.getString("status"), actual.status.wire)
                assertEquals(name, e.getBoolean("canUndo"), actual.canUndo)
            }
        }

        val cardCases = root.getJSONArray("humanApprovalCards")
        for (i in 0 until cardCases.length()) {
            val case = cardCases.getJSONObject(i)
            val name = case.getString("name")
            val projected = AgentApprovalsCore.projectHumanApprovalCard(case.getJSONObject("wire").toString())
            if (case.isNull("expect")) {
                assertNull(name, projected)
            } else {
                val expect = case.getJSONObject("expect")
                assertNotNull(name, projected)
                fun JSONObject.optStr(key: String): String? = if (!has(key) || isNull(key)) null else getString(key)
                assertEquals(name, expect.getString("schema"), projected!!.schema)
                assertEquals(name, expect.getString("actionSummary"), projected.actionSummary)
                assertEquals(name, expect.optStr("targetHost"), projected.targetHost)
                assertEquals(name, expect.optStr("scope"), projected.scope)
                assertEquals(name, expect.optStr("riskClass"), projected.riskClass?.code)
                assertEquals(name, expect.optStr("leaseTtlLabel"), projected.leaseTtlLabel)
                assertEquals(name, expect.optStr("safeOrigin"), projected.safeOrigin)
                assertEquals(name, expect.optStr("unverifiedAgentReason"), projected.unverifiedAgentReason)
                val expectFields = expect.getJSONArray("signedDisplayFields")
                assertEquals(name, expectFields.length(), projected.signedDisplayFields.size)
                for (j in 0 until expectFields.length()) {
                    assertEquals(name, expectFields.getJSONObject(j).getString("value"), projected.signedDisplayFields[j].value)
                }
            }
        }
    }

    @Test
    fun controllerDeduplicatesRevokeAndUndoUntilListUpdates() = runTest(UnconfinedTestDispatcher()) {
        val gate = CompletableDeferred<Boolean>()
        var leaseCalls = 0
        var undoCalls = 0
        val lease = ScopedTaskLeaseView("lease-1", "sha256:abc", listOf("Studio"), ApprovalRiskClass.R3, now + 60_000L)
        val receipt = ApprovalReceiptView("rcpt-1", "Studio", now - 5_000L, ApprovalReceiptStatus.ACCEPTED, undo = ApprovalReceiptUndoState.AVAILABLE)
        val controller = AgentApprovalsController(
            initial = AgentApprovalsState(activeLeases = listOf(lease), receipts = listOf(receipt)),
            scope = this,
            onRevokeLease = {
                leaseCalls++
                gate.await()
            },
            onUndoReceipt = {
                undoCalls++
                true
            },
        )

        controller.revokeLease("lease-1")
        controller.revokeLease("lease-1")
        assertEquals(1, leaseCalls)
        assertEquals(ApprovalRowActionStatus.PENDING, controller.state.value.leaseActions["lease-1"])

        // Failure resets to FAILED so user can retry.
        gate.complete(false)
        assertEquals(ApprovalRowActionStatus.FAILED, controller.state.value.leaseActions["lease-1"])

        // Undo succeeds and stays PENDING until receipt reflects UNDONE (untilGone).
        controller.undoReceipt("rcpt-1")
        controller.undoReceipt("rcpt-1")
        assertEquals(1, undoCalls)
        assertEquals(ApprovalRowActionStatus.PENDING, controller.state.value.undoActions["rcpt-1"])

        controller.updateSnapshot(receipts = listOf(receipt.copy(undo = ApprovalReceiptUndoState.UNDONE)))
        assertNull(controller.state.value.undoActions["rcpt-1"])
    }

    @Test
    fun humanApprovalCardSanitizesSecretsBidiAndOrigins() {
        assertEquals("https://hub.trygoat.ai:8443", AgentApprovalsCore.extractSafeOrigin("https://user:pass@hub.trygoat.ai:8443/p?token=1#x"))
        assertNull(AgentApprovalsCore.extractSafeOrigin("javascript:alert(1)"))
        assertNull(AgentApprovalsCore.extractSafeOrigin("file:///etc/passwd"))

        val wire = """
            {
              "schema": "human_approval/1",
              "actionSummary": "Rotate host config",
              "targetHost": "mac-studio",
              "scope": "control.config",
              "riskClass": "R4",
              "leaseTtlSeconds": 3600,
              "origin": "https://alice:pw@api.example.com/v1?api_key=sk-abcdefghijklmno",
              "signedDisplayFields": [
                {"label": "Cookie", "value": "sid=topsecret"},
                {"label": "Note", "value": "Bearer supersecrettoken12345"}
              ],
              "unverifiedAgentReason": "Approved by owner \u202Edesrever"
            }
        """.trimIndent()
        val card = AgentApprovalsCore.projectHumanApprovalCard(wire)
        assertNotNull(card)
        assertEquals("https://api.example.com", card!!.safeOrigin)
        assertEquals("1h", card.leaseTtlLabel)
        assertEquals("[redacted]", card.signedDisplayFields[0].value)
        assertFalse(card.signedDisplayFields[1].value.contains("supersecrettoken"))
        assertEquals("Approved by owner desrever", card.unverifiedAgentReason)
    }

    @Test
    fun settingsHubAndRoutesExposeAgentApprovals() {
        assertEquals(GoatRouteName.SettingsAgentApprovals, SettingsSuiteRoutes.nameOf(SettingsRoute.AGENT_APPROVALS))
        assertEquals(SettingsRoute.AGENT_APPROVALS, SettingsSuiteRoutes.routeOf(GoatRouteName.SettingsAgentApprovals))
        assertNull(SettingsSuiteRoutes.goatRoute(SettingsTarget.Inbox))

        val visibility = SettingsSurfaceVisibility(
            hostMode = true,
            showGoat2AccountRow = true,
            showHubDevicesRow = false,
            showServerSettingsSection = false,
            showScheduledTasksRow = false,
            showGoatConnectComingSoonRow = false,
            showAccountRow = false,
            showNotificationsRow = true,
            serverTargetCount = 0,
            goat2MemoryTargets = emptyList(),
            v1MemoryTargets = emptyList(),
            goatBotHomeSupported = true,
        )
        val sections = SettingsHub.build(visibility, SettingsHubInputs())
        val allRoutes = sections.flatMap { it.rows }.mapNotNull { it.route }
        assertTrue(SettingsRoute.AGENT_APPROVALS in allRoutes)
        assertEquals(setOf(SettingsHostSection.CONNECTORS), SettingsRoute.AGENT_APPROVALS.neededSections)

        val searchResults = SettingsSearch.filter(sections, "revoke").flatMap { it.rows }
        assertTrue(searchResults.any { it.route == SettingsRoute.AGENT_APPROVALS })
    }

    @Test
    fun standingStatusReflectsReachabilityAndLoadFailures() {
        val base = SettingsSuiteFixtures.snapshot()
        assertEquals(
            StandingApprovalsLoadStatus.READY,
            resolveStandingApprovalsStatus(base.copy(connectorsReachable = true, connectorsLoadFailed = false)),
        )
        assertEquals(
            StandingApprovalsLoadStatus.ERROR,
            resolveStandingApprovalsStatus(base.copy(connectorsReachable = false, connectorsLoadFailed = false)),
        )
        assertEquals(
            StandingApprovalsLoadStatus.ERROR,
            resolveStandingApprovalsStatus(base.copy(connectorsReachable = true, connectorsLoadFailed = true)),
        )
    }

    @Test
    fun viewModelRevokeConnectorGrantResultReportsSlowPendingAndRefusedFailure() = runTest(UnconfinedTestDispatcher()) {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        try {
            val base = SettingsSuiteFixtures.snapshot().copy(
                connectorsReachable = true,
                connectorsLoadFailed = false,
                connectorGrants = listOf(
                    SettingsConnectorGrant(
                        grantId = "g1",
                        connectorId = "gmail",
                        accountId = "me@example.com",
                        action = "send_email",
                        target = "team@example.com",
                    ),
                ),
            )
            val firstGate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
            val secondGate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
            var revokeCalls = 0
            val delegate = PreviewSettingsSuiteService()
            val fakeService = object : SettingsSuiteService by delegate {
                override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = M4CResult.Success(base)
                override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
                    if (mutation is SettingsMutation.Act && mutation.id == SettingsControlIds.CONNECTOR_GRANT_REVOKE_PREFIX + "g1") {
                        revokeCalls++
                        return if (revokeCalls == 1) firstGate.await() else secondGate.await()
                    }
                    return M4CResult.Success(base)
                }
            }
            val viewModel = SettingsSuiteViewModel(fakeService)
            val perm = StandingPermissionView(
                grantId = "g1",
                app = "Gmail",
                account = "me@example.com",
                action = "send_email",
                target = "team@example.com",
                canRevoke = true,
                localGrantKey = "g1",
            )
            val controller = AgentApprovalsController(
                initial = AgentApprovalsState(standing = listOf(perm)),
                scope = this,
                onRevokeStanding = { viewModel.revokeConnectorGrantResult(it.localGrantKey) },
            )

            // Slow revoke stays PENDING and deduplicates a second tap.
            controller.revokeStanding(perm)
            controller.revokeStanding(perm)
            assertEquals(1, revokeCalls)
            assertEquals(ApprovalRowActionStatus.PENDING, controller.state.value.standingActions["g1"])

            // Refused revoke marks the row FAILED so it warns that the grant may still be active.
            firstGate.complete(M4CResult.Failure(M4CServiceError.ValidationFailed("Host refused revoke")))
            assertEquals(ApprovalRowActionStatus.FAILED, controller.state.value.standingActions["g1"])

            // Retry succeeds and updates the ViewModel snapshot without the revoked grant.
            controller.revokeStanding(perm)
            assertEquals(2, revokeCalls)
            assertEquals(ApprovalRowActionStatus.PENDING, controller.state.value.standingActions["g1"])
            secondGate.complete(M4CResult.Success(base.copy(connectorGrants = emptyList())))
            assertNull(controller.state.value.standingActions["g1"])
            val loaded = viewModel.uiState.value.loadState as? SettingsSuiteLoadState.Loaded
            assertNotNull(loaded)
            assertTrue(loaded!!.snapshot.connectorGrants.isEmpty())
        } finally {
            Dispatchers.resetMain()
        }
    }

    @Test
    fun humanApprovalCardEnforcesStrictSchemaAndNeverPullsUnsignedRootFields() {
        val missingSchema = """{"kind":"approval","humanApproval":{"actionSummary":"Untyped"}}"""
        assertNull(AgentApprovalsCore.projectHumanApprovalCard(missingSchema))

        val unsignedRoot = """
            {
              "kind": "approval",
              "summary": "Agent-written spoofed summary",
              "targetHost": "spoofed-host",
              "origin": "https://spoofed.example.com",
              "humanApproval": {
                "schema": "human_approval/1",
                "riskClass": "R2",
                "origin": "GOAT Bot",
                "signedDisplayFields": [
                  {"label": "Callback", "value": "(HTTPS://alice:pa,ss;1@api.example.com/hook?token=abc)\nhttps://a.example/x,https://opaquetoken@other.example.com/y"}
                ]
              }
            }
        """.trimIndent()
        val card = AgentApprovalsCore.projectHumanApprovalCard(unsignedRoot)
        assertNotNull(card)
        assertEquals("", card!!.actionSummary)
        assertNull(card.targetHost)
        assertNull(card.safeOrigin)
        val callbackVal = card.signedDisplayFields[0].value
        assertFalse(callbackVal.contains("pa,ss"))
        assertFalse(callbackVal.contains("token=abc"))
        assertFalse(callbackVal.contains("opaquetoken"))
        assertTrue(callbackVal.contains("(https://api.example.com)"))
        assertTrue(callbackVal.contains("https://a.example/x,https://other.example.com"))
    }

    @Test
    fun rustEnvelopeDecodesBotAllowLocalGrantKeyFromRevokeTarget() {
        val rustId = AgentApprovalsCore.botAllowGrantId("bot-1", "gmail", "me@example.com", "search_mail")
        val envelope = JSONObject()
            .put("ok", true)
            .put(
                "data",
                JSONObject()
                    .put("waitingCount", 0)
                    .put("activeLeases", org.json.JSONArray())
                    .put(
                        "standing",
                        org.json.JSONArray().put(
                            JSONObject()
                                .put("grantId", rustId)
                                .put("app", "Gmail")
                                .put("account", "me@example.com")
                                .put("action", "search_mail")
                                .put("bot", "Reviewer")
                                .put("revokeKind", "bot_readonly_allow")
                                .put(
                                    "revokeBotAllow",
                                    JSONObject()
                                        .put("botId", "bot-1")
                                        .put("connectorId", "gmail")
                                        .put("accountId", "me@example.com")
                                        .put("toolName", "search_mail"),
                                )
                                .put("canRevoke", true),
                        ),
                    )
                    .put("receipts", org.json.JSONArray())
                    .put("defaultReceiptsShown", 5)
                    .put("isEmptyActive", false)
                    .put("isRemoteReadOnly", false),
            )
            .toString()

        val projected = AgentApprovalsCore.decodeProjectionEnvelope(envelope)
        assertNotNull(projected)
        val row = projected!!.standing.single()
        assertEquals(rustId, row.grantId)
        assertEquals("bot-1/gmail/me@example.com/search_mail", row.localGrantKey)
    }

    private fun projectFixtureInput(input: JSONObject): AgentApprovalsProjection {
        val nowMs = input.optLong("nowMs", 0L)
        val remoteId = if (input.has("remoteMachineId") && !input.isNull("remoteMachineId")) input.optString("remoteMachineId") else null
        val isRemote = !remoteId.isNullOrBlank()
        val botNames = buildMap {
            val arr = input.optJSONArray("bots") ?: return@buildMap
            for (i in 0 until arr.length()) {
                val b = arr.optJSONObject(i) ?: continue
                put(b.optString("id"), b.optString("name"))
            }
        }
        val snapshot = input.optJSONObject("connectorsSnapshot")
        val appNames = buildMap {
            val arr = snapshot?.optJSONArray("connectors") ?: return@buildMap
            for (i in 0 until arr.length()) {
                val c = arr.optJSONObject(i) ?: continue
                put(c.optString("id"), c.optString("displayName"))
            }
        }
        val standing = buildList {
            val grants = snapshot?.optJSONArray("standingGrants")
            if (grants != null) {
                for (i in 0 until grants.length()) {
                    val g = grants.optJSONObject(i) ?: continue
                    val grantId = g.optString("grantId")
                    val connectorId = g.optString("connectorId")
                    add(
                        StandingPermissionView(
                            grantId = grantId,
                            app = appNames[connectorId] ?: connectorId,
                            account = g.optString("accountId"),
                            action = g.optString("action"),
                            target = g.optString("recipientOrTarget").ifBlank { null },
                            createdAtMs = if (g.has("createdAtMs") && !g.isNull("createdAtMs")) g.optLong("createdAtMs") else null,
                            revokeKind = StandingRevokeKind.STANDING_GRANT,
                            canRevoke = !isRemote,
                            localGrantKey = grantId,
                        ),
                    )
                }
            }
            val allows = snapshot?.optJSONArray("botReadOnlyAllows")
            if (allows != null) {
                for (i in 0 until allows.length()) {
                    val a = allows.optJSONObject(i) ?: continue
                    val botId = a.optString("botId")
                    val connectorId = a.optString("connectorId")
                    val accountId = a.optString("accountId")
                    val toolName = a.optString("toolName")
                    add(
                        StandingPermissionView(
                            grantId = AgentApprovalsCore.botAllowGrantId(botId, connectorId, accountId, toolName),
                            app = appNames[connectorId] ?: connectorId,
                            account = accountId,
                            action = toolName,
                            bot = botNames[botId] ?: botId,
                            revokeKind = StandingRevokeKind.BOT_READONLY_ALLOW,
                            revokeBotAllow = BotReadOnlyAllowTarget(botId, connectorId, accountId, toolName),
                            canRevoke = !isRemote,
                            localGrantKey = "$botId/$connectorId/$accountId/$toolName",
                        ),
                    )
                }
            }
        }
        val leases = buildList {
            val arr = input.optJSONArray("activeLeases") ?: return@buildList
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val risk = ApprovalRiskClass.parse(o.optString("riskClass")) ?: continue
                val nodes = buildList {
                    val n = o.optJSONArray("targetNodes")
                    if (n != null) for (j in 0 until n.length()) add(n.optString(j))
                }
                add(
                    ScopedTaskLeaseView(
                        leaseId = o.optString("leaseId"),
                        planHash = o.optString("planHash"),
                        targetNodes = nodes,
                        riskClass = risk,
                        expiresAtMs = o.optLong("expiresAtMs"),
                        signedDisplayFields = HumanApprovalProjection.parseFields(o.optJSONArray("signedDisplayFields")),
                        unverifiedAgentReason = if (o.has("unverifiedAgentReason") && !o.isNull("unverifiedAgentReason")) o.optString("unverifiedAgentReason") else null,
                    ),
                )
            }
        }
        val receipts = buildList {
            val arr = input.optJSONArray("receipts") ?: return@buildList
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val status = ApprovalReceiptStatus.parse(o.optString("status")) ?: continue
                add(
                    ApprovalReceiptView(
                        receiptId = o.optString("receiptId"),
                        targetNode = o.optString("targetNode"),
                        decidedAtMs = o.optLong("decidedAtMs"),
                        status = status,
                        signedDisplayFields = HumanApprovalProjection.parseFields(o.optJSONArray("signedDisplayFields")),
                        unverifiedAgentReason = if (o.has("unverifiedAgentReason") && !o.isNull("unverifiedAgentReason")) o.optString("unverifiedAgentReason") else null,
                        undo = ApprovalReceiptUndoState.parse(if (o.has("undo") && !o.isNull("undo")) o.optString("undo") else null),
                    ),
                )
            }
        }
        return AgentApprovalsCore.projectFromState(
            waitingCount = input.optInt("waitingCount", 0),
            activeLeases = leases,
            standing = standing,
            receipts = receipts,
            nowMs = nowMs,
            remoteMachineId = remoteId,
            supportsLeaseRevoke = input.optBoolean("supportsLeaseRevoke", false),
            supportsReceiptUndo = input.optBoolean("supportsReceiptUndo", false),
        )
    }
}

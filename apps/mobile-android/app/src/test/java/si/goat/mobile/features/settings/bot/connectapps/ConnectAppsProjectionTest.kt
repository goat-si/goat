package si.goat.mobile.features.settings.bot.connectapps

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.provideraccounts.ConnectorMark

/** The answer of a computer as Connect apps reads it: parsing, states, actions, counts, sections and search. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ConnectAppsProjectionTest {
    private fun view(snapshot: JSONObject, local: ConnectAppsLocal = ConnectAppsLocal()) =
        ConnectAppsProjection.project(appsWithPurgeSheet(snapshot), local)

    private fun notion(snapshot: JSONObject, local: ConnectAppsLocal = ConnectAppsLocal()): Pair<ConnectAppState, ConnectAppAction> =
        checkNotNull(view(snapshot, local).app("notion")).let { it.state to it.action }

    @Test
    fun everyStateComesFromWhatTheComputerSays() {
        val signedOut = JSONArray().put(Wire.account("default", "default", needsSignIn = true))
        val cases = listOf(
            "not installed" to Wire.snapshot() to (ConnectAppState.NOT_CONNECTED to ConnectAppAction.ADD_ON_COMPUTER),
            "installed, never signed in" to Wire.snapshot(Wire.connector("notion", "needs_auth", "needs_auth")) to (ConnectAppState.NOT_CONNECTED to ConnectAppAction.SIGN_IN),
            "installing" to Wire.snapshot(Wire.connector("notion", "installing")) to (ConnectAppState.CONNECTING to ConnectAppAction.CONNECTING),
            "signing in on the computer" to Wire.snapshot(Wire.connector("notion", "auth_in_progress")) to (ConnectAppState.CONNECTING to ConnectAppAction.CONNECTING),
            "connected" to Wire.snapshot(Wire.connector("notion", "connected")) to (ConnectAppState.CONNECTED to ConnectAppAction.MANAGE),
            "signed out" to Wire.snapshot(Wire.connector("notion", "needs_auth", "needs_auth") { put("accounts", signedOut) }) to
                (ConnectAppState.SIGN_IN_AGAIN to ConnectAppAction.SIGN_IN_AGAIN),
            "its only account signed out" to Wire.snapshot(Wire.connector("notion", "connected") { put("accounts", signedOut) }) to
                (ConnectAppState.SIGN_IN_AGAIN to ConnectAppAction.SIGN_IN_AGAIN),
            "expired" to Wire.snapshot(Wire.connector("notion", "expired")) to (ConnectAppState.SIGN_IN_AGAIN to ConnectAppAction.SIGN_IN_AGAIN),
            "connected, health asks to sign in" to Wire.snapshot(Wire.connector("notion", "connected", "needs_auth")) to
                (ConnectAppState.SIGN_IN_AGAIN to ConnectAppAction.SIGN_IN_AGAIN),
            "failed" to Wire.snapshot(Wire.connector("notion", "failed")) to (ConnectAppState.FAILED to ConnectAppAction.RETRY),
            "failed check" to Wire.snapshot(Wire.connector("notion", "connected", "degraded")) to (ConnectAppState.FAILED to ConnectAppAction.RETRY),
            "asks for approval" to Wire.snapshot(Wire.connector("notion", "pending_approval") { put("enabled", false) }) to
                (ConnectAppState.PENDING_APPROVAL to ConnectAppAction.REVIEW),
            "asks again" to Wire.snapshot(Wire.connector("notion", "needs_reconsent", "needs_reconsent")) to (ConnectAppState.NEEDS_RECONSENT to ConnectAppAction.REVIEW),
            "turned off" to Wire.snapshot(Wire.connector("notion", "connected") { put("enabled", false) }) to (ConnectAppState.NOT_CONNECTED to ConnectAppAction.CONNECT),
        )
        cases.forEach { (case, expected) -> assertEquals(case.first, expected, notion(case.second)) }
    }

    @Test
    fun anUnavailableAppThatNobodyIsSignedInToIsNotConnected() {
        for (count in 1..2) {
            val figma = Wire.connector("figma", "connected") { put("accounts", accounts(*BooleanArray(count) { true })) }
            val view = view(Wire.snapshot(figma))
            val app = checkNotNull(view.app("figma"))
            assertTrue("The catalog says so", app.unavailable)
            assertEquals(ConnectAppState.SIGN_IN_AGAIN to ConnectAppAction.UNAVAILABLE, app.state to app.action)
            assertEquals(0 to false, view.connectedCount to view.showReauthDot)
            assertTrue(view.sections(ConnectAppsFilter(connectedOnly = true)) { "" }.isEmpty())
        }
        val one = view(Wire.snapshot(Wire.connector("figma", "connected") { put("accounts", accounts(true, false)) }))
        assertEquals("One account still works", ConnectAppState.CONNECTED to 1, one.app("figma")?.state to one.connectedCount)
    }

    private fun accounts(vararg signedOut: Boolean) = JSONArray(signedOut.mapIndexed { index, out -> Wire.account("a$index", "Account $index", needsSignIn = out, isDefault = index == 0) })

    @Test
    fun oneSignedOutAccountOfSeveralAsksForASignInAndTheAppStaysConnected() {
        for (which in listOf(0, 1)) {
            val view = view(Wire.snapshot(Wire.connector("notion", "connected") { put("accounts", accounts(which == 0, which == 1)) }))
            val app = checkNotNull(view.app("notion"))
            assertEquals(ConnectAppState.CONNECTED to ConnectAppAction.SIGN_IN_AGAIN, app.state to app.action)
            assertEquals("The sign-in is for the account that needs it", "a$which", app.signedOutAccountId)
            assertEquals(Triple(true, 1, true), Triple(app.needsReauth, view.connectedCount, view.showReauthDot))
            assertEquals(listOf(ConnectAppsSectionKind.ATTENTION), view.sections(ConnectAppsFilter()) { "" }.filter { "notion" in it.apps.map(ConnectApp::id) }.map { it.kind })
        }
        val nobody = view(Wire.snapshot(Wire.connector("notion", "connected") { put("accounts", accounts(true, true)) }))
        assertEquals(ConnectAppState.SIGN_IN_AGAIN, nobody.app("notion")?.state)
        assertEquals(0 to true, nobody.connectedCount to nobody.showReauthDot)
    }

    @Test
    fun aFailedCheckAfterTheFirstSignInIsAFailure() {
        val app = checkNotNull(view(Wire.snapshot(Wire.connector("notion", "needs_auth", "degraded") { put("accounts", accounts(false)).put("healthDetail", "No tools") })).app("notion"))
        assertEquals(ConnectAppState.FAILED to ConnectAppAction.RETRY, app.state to app.action)
        assertEquals("No tools", app.failureDetail)
    }

    @Test
    fun aGoogleAppThatIsShutKeepsWorkingAndOffersNoSignInForItsOtherAccount() {
        val gmail = Wire.connector("gmail", "connected") { put("accounts", accounts(false, true)) }
        val shipped = ConnectAppsProjection.project(LiveSettingsSuiteParsers.parseConnectorsSnapshot(Wire.snapshot(gmail) { googleOpen() }, null).apps, ConnectAppsLocal())
        for (view in listOf(shipped, view(Wire.snapshot(gmail)))) {
            val app = checkNotNull(view.app("gmail"))
            assertEquals(ConnectAppState.CONNECTED to ConnectAppAction.MANAGE, app.state to app.action)
            assertEquals(Triple(false, true, false), Triple(app.needsReauth, app.unavailable, view.showReauthDot))
        }
        assertEquals("With everything in place it asks", ConnectAppAction.SIGN_IN_AGAIN, view(Wire.snapshot(gmail) { googleOpen() }).app("gmail")?.action)
    }

    @Test
    fun theAddressMadeForDisplayComesFirst() {
        fun email(change: JSONObject.() -> Unit) = LiveSettingsSuiteParsers.parseConnectorsSnapshot(
            Wire.snapshot(Wire.connector("notion", "connected") { put("accounts", JSONArray().put(Wire.account("a", "Work").apply(change))) }), null,
        ).apps.installed.single().accounts.single().email
        assertEquals("shown@example.com", email { put("displayEmail", "shown@example.com").put("email", "raw@example.com") })
        assertEquals("raw@example.com", email { put("displayEmail", JSONObject.NULL).put("email", "raw@example.com") })
        assertNull(email { })
    }

    @Test
    fun aBotOutsideTheMapFollowsTheRuleForUnlistedBots() {
        fun recipient(bot: String?, change: JSONObject.() -> Unit) = LiveSettingsSuiteParsers.parseConnectorsSnapshot(
            Wire.snapshot { put("googleAiTransfer", Wire.ruling("commercial_or_api_confirm", "general")).apply(change) }, null,
        ).apps.recipientFor(AiRecipient(botId = bot, providerInstanceId = "codex:work"))
        val listed: JSONObject.() -> Unit = {
            put("googleAiTransferPerBot", JSONObject().put("goat", Wire.ruling("enterprise_policy_blocked", "bot")).put("odd", Wire.ruling("something_new", "odd")))
        }
        assertEquals("A block this version does not know is a block", AiTransferBranch.BLOCKED, recipient("goat", listed).branch)
        assertEquals(AiTransferBranch.PERSONAL_PLAN_CONFIRM, recipient("odd", listed).branch)
        assertEquals("general", recipient("other", listed).fingerprint)
        val unreadable: JSONObject.() -> Unit = {
            put("googleAiTransferPerBot", "?").put("googleAiTransferPerProvider", JSONObject().put("codex:work", Wire.ruling("local_only", "provider")))
        }
        val careful = recipient("goat", unreadable)
        assertEquals("Rules that cannot be read open nothing", AiTransferBranch.PERSONAL_PLAN_CONFIRM to false, careful.branch to careful.fromComputer)
        assertEquals("Without a bot its provider decides", "provider", recipient(null, unreadable).fingerprint)
    }

    @Test
    fun whatThePhoneKnowsFillsTheGapsAndNeverHidesAConnection() {
        val fresh = Wire.snapshot(Wire.connector("notion", "needs_auth", "needs_auth"))
        assertEquals(ConnectAppState.CONNECTING to ConnectAppAction.CONNECTING, notion(fresh, ConnectAppsLocal(connecting = setOf("notion"))))
        assertEquals(ConnectAppState.CANCELLED to ConnectAppAction.RETRY, notion(fresh, ConnectAppsLocal(cancelled = setOf("notion"))))
        assertEquals(ConnectAppState.FAILED to ConnectAppAction.RETRY, notion(fresh, ConnectAppsLocal(failed = setOf("notion"))))
        val connected = Wire.snapshot(Wire.connector("notion", "connected"))
        assertEquals(ConnectAppState.CONNECTED, notion(connected, ConnectAppsLocal(cancelled = setOf("notion"))).first)
        assertEquals(ConnectAppState.CONNECTED, notion(connected, ConnectAppsLocal(failed = setOf("notion"))).first)
    }

    @Test
    fun aBotsRequestToInstallShowsBeforeTheAppIsInstalled() {
        val asked = Wire.snapshot { put("pendingApprovals", JSONArray().put(JSONObject().put("kind", "install_preview").put("approvalId", "a1").put("approvalHash", "h1").put("connectorId", "notion"))) }
        val app = checkNotNull(view(asked).app("notion"))
        assertEquals(ConnectAppState.PENDING_APPROVAL to ConnectAppAction.REVIEW, app.state to app.action)
        assertEquals("h1", app.approval?.approvalHash)
        val held = Wire.snapshot(Wire.connector("notion", "connected")) {
            put("pendingApprovals", JSONArray().put(JSONObject().put("kind", "external_action").put("approvalId", "a2").put("connectorId", "notion")))
        }
        assertEquals("A held action is not a request to install", ConnectAppState.CONNECTED, notion(held).first)
    }

    @Test
    fun connectIsOfferedOnlyWhereThePhoneCanInstall() {
        val old = view(Wire.snapshot())
        assertTrue("An older computer promises nothing", old.apps.filter { it.channelPlatform == null && !it.unavailable }.all { it.action == ConnectAppAction.ADD_ON_COMPUTER })
        val refuses = view(Wire.snapshot { googleOpen().put("phoneCanInstallCatalog", false) })
        assertEquals(ConnectAppAction.ADD_ON_COMPUTER, refuses.app("gmail")?.action)
        val able = view(Wire.snapshot { googleOpen().put("phoneCanInstallCatalog", true) })
        assertEquals(ConnectAppAction.CONNECT, able.app("notion")?.action)
        assertEquals(ConnectAppAction.CONNECT, able.app("gmail")?.action)
        val released = view(Wire.snapshot { put("phoneCanInstallCatalog", true).getJSONArray("catalog").apply { getJSONObject(1).put("topic", "productivity") }.appleApps().remove("unavailableReason") })
        assertEquals("Mac apps are set up on the Mac", ConnectAppAction.ADD_ON_COMPUTER, released.app("apple-apps")?.action)
    }

    @Test
    fun theCatalogIsReadWithAndWithoutTheNewerFields() {
        val old = LiveSettingsSuiteParsers.parseConnectorsSnapshot(Wire.snapshot(), null).apps
        assertEquals("Every entry except GitHub", 17, old.catalog.size)
        assertNull(old.recommendedIds)
        assertFalse(old.phoneCanInstallCatalog)
        assertTrue(old.catalog.all { it.featured == null && it.topic == null })
        val newer = Wire.snapshot(
            Wire.connector("gmail", "connected") { put("accounts", JSONArray().put(Wire.account("default", "default", email = "jun@example.com"))) },
        ) {
            put("recommendedIds", JSONArray(listOf("linear", "gmail", "unknown-app"))).put("phoneCanInstallCatalog", true)
            getJSONArray("catalog").getJSONObject(1).put("topic", "design").put("featured", true)
        }
        val parsed = LiveSettingsSuiteParsers.parseConnectorsSnapshot(newer, null).apps
        assertEquals(ConnectAppTopic.DESIGN, parsed.catalog.first { it.id == "notion" }.topic)
        assertEquals("jun@example.com", parsed.installed.single().accounts.single().email)
        val view = view(newer)
        assertEquals("Connected and unknown apps are not recommended", listOf("linear"), view.recommendedIds)
        assertEquals(listOf("notion"), view.featuredIds)
        assertEquals(ConnectAppTopic.DESIGN, view.app("notion")?.topic)
        val empty = view(JSONObject())
        assertTrue(empty.apps.isEmpty() && empty.topics.isEmpty() && empty.connectedCount == 0)
    }

    @Test
    fun onlyConnectedAppsCountAndOnlyASignInRaisesTheDot() {
        val signedOut = JSONArray().put(Wire.account("default", "default", needsSignIn = true))
        val snapshot = Wire.snapshot(
            Wire.connector("notion", "connected"), Wire.connector("linear", "connected", "degraded"), Wire.connector("figma", "needs_reconsent"),
            Wire.connector("my-tool", "connected") { put("catalogPresetId", JSONObject.NULL).put("displayName", "My tool") },
        ) { put("channels", JSONArray(listOf(Wire.channel("github", true), Wire.channel("slack", false)))) }
        val calm = view(snapshot)
        assertEquals("Notion and My tool, and not the GitHub sign-in", 2, calm.connectedCount)
        assertFalse("A failure or a changed app is no sign-in", calm.showReauthDot)
        assertTrue(calm.app("my-tool")!!.custom)
        snapshot.getJSONArray("connectors").getJSONObject(0).put("accounts", signedOut)
        assertTrue(view(snapshot).showReauthDot)
        snapshot.getJSONArray("connectors").getJSONObject(0).put("enabled", false)
        assertFalse("An app that was turned off asks for nothing", view(snapshot).showReauthDot)
    }

    @Test
    fun topicsAreThoseThatHaveAnApp() {
        assertEquals("Design and Device hold only apps nobody can connect yet", listOf(ConnectAppTopic.PRODUCTIVITY, ConnectAppTopic.COMMUNICATION, ConnectAppTopic.DEVELOPER), view(Wire.snapshot()).topics)
        val small = Wire.snapshot { put("catalog", JSONArray(listOf(Wire.catalogApp("canvas", "Canvas") { put("topic", "design") }))).put("channels", JSONArray()) }
        assertEquals(listOf(ConnectAppTopic.DESIGN), view(small).topics)
        assertTrue("Templates that cannot be used yet are left out", view(Wire.snapshot()).app("generic-rest-api-key") == null)
    }

    @Test
    fun googleTurnsToOneTapWhenTheComputerHasItsOwnClient() {
        val guided = Wire.snapshot(Wire.connector("google-calendar", "needs_auth", "needs_auth"))
        assertEquals(ConnectSignInMode.GUIDED_CLIENT, view(guided).app("google-calendar")?.signInMode)
        guided.getJSONArray("catalog").let { all -> (0 until all.length()).map(all::getJSONObject).single { it.getString("id") == "google-calendar" } }.put("managedOauthClient", true)
        assertEquals(ConnectSignInMode.ONE_TAP, view(guided).app("google-calendar")?.signInMode)
        assertTrue("Consent stays when the client changes", view(guided).app("google-calendar")!!.sharesGoogleData)
    }

    @Test
    fun googleDataIsRecognisedByCatalogIdAndAddress() {
        val byAddress = Wire.connector("work-mail", "needs_auth", "needs_auth") {
            put("catalogPresetId", JSONObject.NULL)
            getJSONObject("spec").put("url", "https://gmailmcp.googleapis.com/mcp/v1")
        }
        val lookalike = Wire.connector("other", "needs_auth", "needs_auth") {
            put("catalogPresetId", JSONObject.NULL)
            getJSONObject("spec").put("url", "https://googleapis.com.example.org/mcp")
        }
        val all = view(Wire.snapshot(byAddress, lookalike))
        assertEquals(
            setOf("gmail", "google-calendar", "google-drive", "google-docs", "google-sheets", "google-slides", "work-mail"),
            all.apps.filter { it.sharesGoogleData }.map { it.id }.toSet(),
        )
        val withoutCatalog = Wire.snapshot(Wire.connector("gmail", "needs_auth")) { remove("catalog") }
        assertTrue(view(withoutCatalog).app("gmail")!!.sharesGoogleData)
    }

    private fun JSONObject.entry(id: String): JSONObject = getJSONArray("catalog").let { all -> (0 until all.length()).map(all::getJSONObject).single { it.getString("id") == id } }

    private fun JSONArray.appleApps(): JSONObject = (0 until length()).map(::getJSONObject).single { it.getString("id") == "apple-apps" }

    @Test
    fun aComputerTooOldToSayItIsNotTakenAtItsWord() {
        val old = Wire.snapshot(Wire.connector("figma", "needs_auth", "needs_auth")).apply { listOf("figma", "apple-apps").forEach { entry(it).remove("unavailableReason") } }
        for (id in listOf("figma", "apple-apps")) assertEquals(id, ConnectAppAction.UNAVAILABLE, view(old).app(id)?.action)
        old.entry("notion").put("topic", "productivity")
        assertEquals("A newer computer that gives no reason means that it works", ConnectAppAction.SIGN_IN, view(old).app("figma")?.action)
    }

    @Test
    fun anAppNobodyCanConnectYetSaysSo() {
        val wire = Wire.snapshot { put("phoneCanInstallCatalog", true).put("recommendedIds", JSONArray(listOf("figma", "notion"))) }.apply { entry("figma").put("featured", true) }
        val closed = view(wire)
        assertEquals(ConnectAppAction.UNAVAILABLE, closed.app("figma")?.action)
        assertFalse(closed.app("figma")!!.canInstall)
        assertEquals("It is not put forward", listOf("notion"), closed.recommendedIds)
        assertFalse("figma" in closed.featuredIds)
        val connected = view(Wire.snapshot(Wire.connector("figma", "connected")))
        assertEquals("Someone who has it keeps it", ConnectAppAction.MANAGE, connected.app("figma")?.action)
        for (state in listOf("needs_auth", "expired", "failed")) assertEquals(state, ConnectAppAction.UNAVAILABLE, view(Wire.snapshot(Wire.connector("figma", state))).app("figma")?.action)
    }

    @Test
    fun whatAnAppAsksToDoIsReadWithItsClientsAndRulings() {
        val snapshot = Wire.snapshot(Wire.connector("google-calendar", "needs_reconsent", "needs_reconsent")) {
            put("reviewTools", JSONObject().put("google-calendar", JSONArray(listOf("list_events", "create_event")))).put("ownClientIds", JSONArray().put("google-calendar"))
            put("googleAiTransfer", JSONObject().put("policy", "something_new").put("providerId", "claudeAgent").put("planTier", "max").put("accountId", "digest"))
        }
        val app = checkNotNull(view(snapshot).app("google-calendar"))
        assertEquals(listOf("list_events", "create_event") to true, app.reviewTools to app.hasOwnClient)
        val input = LiveSettingsSuiteParsers.parseConnectorsSnapshot(snapshot, null).apps
        val recipient = input.recipientFor(AiRecipient())
        assertEquals("A ruling this version does not know gets the careful question", AiTransferBranch.PERSONAL_PLAN_CONFIRM, recipient.branch)
        assertEquals("Claude" to "Anthropic", recipient.aiName to recipient.company)
        assertFalse("The account digest goes nowhere", recipient.toString().contains("digest"))
    }

    @Test
    fun everyAppHasAnIdOfItsOwn() {
        val names = listOf("github", "slack", "discord", "telegram", "notion")
        val all = view(Wire.snapshot(*names.map { id -> Wire.connector(id, "connected") { put("catalogPresetId", JSONObject.NULL) } }.toTypedArray())).apps
        assertEquals(all.map { it.id }.distinct(), all.map { it.id })
        assertEquals("The connector and the channel are both there", listOf(null, "slack"), all.filter { it.id.endsWith("slack") }.map { it.connectorId })
        assertEquals("A server a person named github is the only GitHub", listOf("github"), all.filter { it.id.endsWith("github") }.map { it.connectorId })
    }

    /** GitHub is signed in to under Source Control. [Wire] is an older computer, which still lists it next to the channels. */
    @Test
    fun gitHubIsNoAppToConnect() {
        val catalog = Wire.snapshot { put("recommendedIds", JSONArray(listOf("github", "notion"))) }
        val withoutCatalog = Wire.snapshot { put("catalog", JSONArray()) }
        for ((why, snapshot) in listOf("with a catalog" to catalog, "without a catalog" to withoutCatalog)) {
            val view = view(snapshot)
            assertTrue("$why: Slack stays", view.app("slack") != null)
            assertTrue("$why: ${view.apps.map { it.id }}", view.apps.none { "github" in it.id || it.channelPlatform == "github" })
            assertFalse(why, "github" in view.recommendedIds || "github" in view.featuredIds)
        }
    }

    @Test
    fun aGoogleAppIsKnownByItsCategoryOnBothPages() {
        val snapshot = Wire.snapshot(Wire.connector("google-forms", "needs_auth", "needs_auth")).apply { getJSONArray("catalog").put(Wire.google("google-forms", "Google Forms")) }
        val parsed = LiveSettingsSuiteParsers.parseConnectorsSnapshot(snapshot, null)
        assertTrue(parsed.connectors.single().googleWorkspace)
        assertTrue(view(snapshot).app("google-forms")!!.sharesGoogleData)
    }

    @Test
    fun aProviderWithoutANameHereIsNotGivenAnothers() {
        val snapshot = Wire.snapshot { put("googleAiTransfer", JSONObject().put("policy", "personal_plan_confirm").put("providerId", "brand-new-ai").put("fingerprint", "f")) }
        val recipient = LiveSettingsSuiteParsers.parseConnectorsSnapshot(snapshot, null).apps.recipientFor(AiRecipient(aiName = "ChatGPT", company = "OpenAI", trainingHelpUrl = "https://x"))
        assertEquals(listOf(null, null, null), listOf(recipient.aiName, recipient.company, recipient.trainingHelpUrl))
    }

    @Test
    fun theListIsSortedIntoSectionsWithoutRepeatingAnApp() {
        val sections = view(Wire.snapshot(Wire.connector("linear", "failed"))).sections(ConnectAppsFilter()) { "" }
        assertEquals(
            listOf(ConnectAppsSectionKind.ATTENTION, ConnectAppsSectionKind.RECOMMENDED, ConnectAppsSectionKind.FEATURED, ConnectAppsSectionKind.MORE), sections.map { it.kind },
        )
        val shown = sections.flatMap { section -> section.apps.map { it.id } }
        assertEquals(shown.distinct(), shown)
        assertEquals(16, shown.size)
        val design = view(Wire.snapshot()).sections(ConnectAppsFilter(topic = ConnectAppTopic.DESIGN)) { "" }
        assertEquals(listOf("figma"), design.single().apps.map { it.id })
        val connected = view(Wire.snapshot(Wire.connector("notion", "connected"), Wire.connector("linear", "expired"))).sections(ConnectAppsFilter(connectedOnly = true)) { "" }
        assertEquals("What needs a sign-in comes first", listOf("linear", "notion"), connected.single().apps.map { it.id })
    }

    @Test
    fun searchFindsNamesWordsAccountsAndKoreanInTheMaking() {
        val view = view(Wire.snapshot(Wire.connector("notion", "connected") { put("accounts", JSONArray().put(Wire.account("a", "Work", email = "jun@acme.com"))) }))
        val words = { app: ConnectApp -> if (app.id == "figma") "디자인과 댓글을 살펴봐요." else "" }
        fun found(query: String) = view.sections(ConnectAppsFilter(query = query), words).flatMap { section -> section.apps.map { it.id } }
        assertEquals(listOf("notion"), found("노션"))
        assertEquals("The syllable is still being typed", listOf("notion"), found("노ㅅ"))
        assertEquals(listOf("figma"), found("댓글"))
        assertEquals(listOf("google-calendar"), found("  google cal"))
        assertEquals(listOf("notion"), found("acme"))
        assertTrue(found("zzz").isEmpty())
        assertEquals("A topic does not limit a search", listOf("notion"), view.sections(ConnectAppsFilter("노션", ConnectAppTopic.DESIGN), words).single().apps.map { it.id })
    }

    @Test
    fun everyCatalogAppHasADrawingOfItsOwn() {
        val ids = LiveSettingsSuiteParsers.parseConnectorsSnapshot(Wire.snapshot(), null).apps.catalog.filter { it.ready && it.channelPlatform == null }.map { it.id }
        val marks = ids.map(ConnectorMark::of)
        assertFalse(ConnectorMark.PLUG in marks)
        assertEquals(marks.size, marks.toSet().size)
        assertEquals(ConnectorMark.PLUG, ConnectorMark.of("my-own-server"))
        assertEquals(ConnectorMark.LINEAR, ConnectorMark.of("linear-mcp"))
    }
}

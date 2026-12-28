package si.goat.mobile.features.settings.machines.cloudagents

import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectCloudAgentsUniFfi
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.features.devtools.CoreValueResult

/** Starting a cloud session from the phone: the models and efforts of one account, and a start that never runs on another model. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CloudStartTest {
    private val app = CloudStartPlace("github.com/acme/app")
    private val claude = CloudAccountRef("claudeCloud", "claude-1")
    private val codex = CloudAccountRef("codexCloud", "codex-1")
    private val antigravity = CloudAccountRef("antigravityCloud", "antigravity")
    private val devin = CloudAccountRef("devinCloud", "devin-work")
    private val strings = CloudStartStrings(Locale.US)

    private val CloudStartModel.state get() = uiState.value
    private val CloudStartModel.form get() = uiState.value.form!!
    private fun CloudStartModel.pick(account: CloudAccountRef) = change(CloudStartChange.Account(account))
    private fun CloudStartModel.pickModel(id: String?) = change(CloudStartChange.Model(id))

    private fun opened(computer: CloudStartComputer, phone: CloudStartPhone = CloudStartPhone()): CloudStartModel =
        phone.page(computer).startPage().apply {
            load()
            type("Fix the login test")
        }

    /** Opus 5.6 at Extra High on the Claude account, for github.com/acme/app. */
    private fun chosen(computer: CloudStartComputer): CloudStartModel = opened(computer).apply {
        pick(claude)
        workIn(app)
        pickModel("claude-opus-5-6")
        change(CloudStartChange.Effort("xhigh"))
    }

    @Test
    fun thePageOpensOnTheAccountTheComputerSelected() {
        val model = opened(CloudStartComputer())
        assertEquals(CloudStartChoice(account = devin), model.form.choice)
        assertEquals(listOf("SWE-2"), model.form.models.map { it.label })
        assertEquals(listOf("App", "Website"), model.state.projects.map { it.title })
    }

    /** The provider names the models while it is asked, and the open page shows them. */
    @Test
    fun aCheckBringsTheModelsOfTheAccountToTheOpenPage() {
        val computer = CloudStartComputer()
        val model = opened(computer)
        computer.whileChecking = { computer.accounts = "learned" }
        model.workIn(app)
        assertEquals(listOf("SWE-3", "Fusion"), model.form.models.map { it.label })
        assertEquals("needs_model", model.form.effortState)
    }

    @Test
    fun anotherAccountKeepsNeitherTheModelNorTheEffort() {
        val model = chosen(CloudStartComputer())
        assertEquals("Claude · Opus 5.6 · Extra High", strings.summary(model.form))
        model.pick(codex)
        assertEquals(CloudStartChoice(account = codex), model.form.choice)
        assertEquals(listOf("GPT-6.1 Terra"), model.form.models.map { it.label })
    }

    @Test
    fun aModelWithoutEffortsClosesTheEffort() {
        val model = chosen(CloudStartComputer())
        model.pickModel("claude-haiku-5")
        assertNull(model.form.choice.effort)
        assertEquals("none", model.form.effortState)
        model.pick(antigravity)
        assertEquals("none", model.form.effortState)
        model.pickModel("gemini-4-neon")
        assertEquals("none", model.form.effortState)
        assertEquals("Gemini 4 Neon", model.form.choice.model?.label)
    }

    /** The answer about the account before says nothing about this one. */
    @Test
    fun aLateCheckOfTheAccountBeforeIsDropped() {
        val computer = CloudStartComputer()
        val model = opened(computer)
        computer.checks.addFirst(CloudStartComputer.NO_ACCESS)
        computer.whileChecking = { model.pick(claude) }
        model.workIn(app)
        assertEquals(claude, model.form.choice.account)
        assertEquals("ready", model.state.check.state)
    }

    @Test
    fun aStartSendsTheChosenModelAndEffort() {
        val computer = CloudStartComputer()
        val model = chosen(computer)
        assertTrue(model.state.canStart)
        model.start()
        val input = computer.starts.single().first.getJSONObject("input")
        assertEquals("claude-1", input.getString("providerInstanceId"))
        assertEquals("claude-opus-5-6", input.getString("model"))
        assertEquals("xhigh", input.getString("effort"))
    }

    /** A page that was opened again reads the accounts twice, and the older answer can come last. */
    @Test
    fun anOlderAnswerAboutTheAccountsIsDropped() {
        val computer = CloudStartComputer()
        val model = opened(computer)
        val late = CompletableDeferred<Unit>()
        computer.whileReading = { late.await() }
        model.load()
        computer.accounts = "learned"
        model.load()
        late.complete(Unit)
        assertEquals(listOf("SWE-3", "Fusion"), model.form.models.map { it.label })
    }

    /** The accounts are read right before the start. Nothing goes out for a model or an effort that is gone, and its name is on the page. */
    @Test
    fun aChoiceTheAccountLostStopsTheStartAndIsNamed() {
        for ((accounts, problem, name) in listOf(Triple("modelLost", "model_gone", "Opus 5.6"), Triple("effortLost", "effort_gone", "Extra High"))) {
            val computer = CloudStartComputer()
            val model = chosen(computer)
            val choice = model.form.choice
            computer.accounts = accounts
            model.start()
            assertTrue(accounts, computer.starts.isEmpty())
            assertEquals(problem, model.form.problem)
            assertEquals("the choice stays in view", choice, model.form.choice)
            assertTrue(accounts, strings.problem(model.form)!!.contains(name))
            assertFalse(model.state.canStart)
            model.change(if (problem == "model_gone") CloudStartChange.Model(null) else CloudStartChange.Effort("high"))
            assertNull(model.form.problem)
            assertTrue(model.state.canStart)
        }
    }

    @Test
    fun aStartNeedsTheAccountsAsTheyAreNow() {
        val computer = CloudStartComputer()
        val model = chosen(computer)
        computer.accountsFailure = CoreValueResult.Failure("Offline.")
        model.start()
        assertTrue(computer.starts.isEmpty())
        assertEquals(CloudStartNotice.Failed(CloudAgentsProblem.Refused("Offline.")), model.state.notice)
        assertFalse(model.state.isStarting)
    }

    @Test
    fun aRepositoryOutOfReachBlocksTheStart() {
        val computer = CloudStartComputer().apply { checks[0] = CloudStartComputer.NO_ACCESS }
        val model = opened(computer)
        model.workIn(app)
        assertFalse(model.state.canStart)
        model.agree()
        assertFalse(model.state.canStart)
    }

    @Test
    fun anUnverifiedRepositoryNeedsThePerson() {
        val computer = CloudStartComputer().apply { checks[0] = CloudStartComputer.UNVERIFIED }
        val model = opened(computer)
        model.workIn(app)
        assertFalse(model.state.canStart)
        model.agree()
        assertTrue(model.state.canStart)
        model.start()
        assertEquals(1, computer.starts.size)
        // Another account is another question.
        model.pick(claude)
        assertFalse(model.state.isAgreed)
    }

    @Test
    fun aHandoffGoesOnFromTheBranchOfTheSession() {
        val computer = CloudStartComputer()
        val sessions = CloudStartPhone().page(computer).apply { load() }
        val from = sessions.uiState.value.sessions.first { it.repository != null && it.branch != null }
        val model = sessions.startPage(handoffFrom = from.id)
        assertTrue(model.state.isHandoff)
        assertEquals(CloudStartPlace(from.repository!!, from.branch), model.state.place)
        model.workIn(null)
        assertEquals("a handoff keeps its repository", from.branch, model.state.place?.branch)
    }

    @Test
    fun aHandoffSendsTheBranchAndTheModel() {
        val computer = CloudStartComputer()
        val model = CloudStartModel(
            send = computer.send, held = CloudAgentsHeldSteps(), sessionRules = CloudStartGolden.sessionRules, rules = CloudStartGolden.rules,
            scope = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.Unconfined), makeId = { "id" }, projects = { emptyList() },
            handoff = CloudStartPlace("github.com/acme/app", "fix/login"), onStarted = {},
        )
        model.load()
        model.pick(codex)
        model.pickModel("gpt-6.1-terra")
        model.type("Fix the login test")
        model.start()
        val input = computer.starts.single().first.getJSONObject("input")
        assertEquals("fix/login", input.getJSONArray("repos").getJSONObject(0).getString("branch"))
        assertEquals("gpt-6.1-terra", input.getString("model"))
    }

    private val lost = CoreValueResult.Failure("Connection lost.")

    /** A start costs money, so the same one keeps its id and another one needs the person. */
    @Test
    fun anUnansweredStartIsNeverSentTwice() {
        val computer = CloudStartComputer()
        val phone = CloudStartPhone()
        val model = opened(computer, phone)
        model.pick(antigravity)
        computer.spawns += listOf(lost, lost)
        model.start()
        assertEquals(CloudStartNotice.Unsure(CloudAgentsProblem.Refused("Connection lost.")), model.state.notice)
        model.start()
        assertEquals(1, computer.starts.map { it.second }.toSet().size)
        model.pickModel("gemini-4-neon")
        model.start()
        assertTrue(model.state.asksForAnother)
        assertEquals(2, computer.starts.size)
        model.start(isAnother = true)
        assertEquals(2, computer.starts.map { it.second }.toSet().size)
        assertNull(phone.held.start)
    }

    @Test
    fun anUnknownStartAsksBeforeTheSameRequestToo() {
        val computer = CloudStartComputer()
        val model = opened(computer)
        model.pick(antigravity)
        computer.spawns += CoreValueResult.Failure("Not known.", errorCode = "unknown_outcome")
        model.start()
        model.start()
        assertTrue(model.state.asksForAnother)
        assertEquals(1, computer.starts.size)
    }

    @Test
    fun aRefusedStartCanBeSentAgain() {
        val computer = CloudStartComputer()
        val model = opened(computer)
        model.pick(antigravity)
        computer.spawns += CoreValueResult.Failure("The account is paused.", errorCode = "failed_precondition")
        model.start()
        assertEquals(CloudStartNotice.Failed(CloudAgentsProblem.Refused("The account is paused.")), model.state.notice)
        model.start()
        assertEquals(2, computer.starts.map { it.second }.toSet().size)
        assertFalse(model.state.asksForAnother)
    }

    /** Only an answer or the person settles a start. The list can show it while nobody looks. */
    @Test
    fun theListOfSessionsDoesNotSettleAnUnansweredStart() {
        val computer = CloudStartComputer()
        val phone = CloudStartPhone()
        val sessions = phone.page(computer)
        val model = sessions.startPage()
        model.load()
        model.type("Fix the login test")
        model.pick(antigravity)
        computer.spawns += lost
        model.start()
        phone.nowMs += 60_000
        sessions.load()
        model.pickModel("gemini-4-neon")
        model.start()
        assertTrue(model.state.asksForAnother)
        assertEquals(1, computer.starts.size)
    }

    @Test
    fun anUnansweredStartIsKnownAfterTheAppRestarts() {
        val disk = CloudStartDisk()
        val computer = CloudStartComputer()
        val before = opened(computer, CloudStartPhone(disk))
        before.pick(antigravity)
        computer.spawns += listOf(lost, lost)
        before.start()
        assertFalse("the task stays off the disk", disk.text.orEmpty().contains("login"))

        val phone = CloudStartPhone(disk, ids = 100)
        val model = opened(computer, phone)
        model.pick(antigravity)
        model.start()
        assertEquals("the same start keeps its id", 1, computer.starts.map { it.second }.toSet().size)
        model.pickModel("gemini-4-neon")
        model.start()
        assertTrue(model.state.asksForAnother)
        model.start(isAnother = true)
        assertNull(disk.text)
    }

    @Test
    fun aStartedSessionIsShownAndItsPageIsGivenUp() {
        val computer = CloudStartComputer()
        val sessions = CloudStartPhone().page(computer).apply { load() }
        val model = sessions.startPage()
        assertSame("going back keeps the text", model, sessions.startPage())
        model.load()
        model.type("Fix the login test")
        model.pick(antigravity)
        model.start()
        val started = sessions.uiState.value.startedId
        assertNotNull(started)
        assertEquals(1, sessions.uiState.value.sessions.count { it.id == started })
        assertNotSame(model, sessions.startPage())
        sessions.startedIsOpen()
        assertNull(sessions.uiState.value.startedId)
    }

    @Test
    fun onlyProjectsOfTheMachineWithARepositoryAreOffered() {
        fun project(environment: String, id: String, repository: String?, isArchived: Boolean = false) = NewTaskProject(
            environmentId = environment, id = id, title = id, workspaceRoot = "/$id", repositoryKey = repository, isArchived = isArchived,
        )
        val catalog = NewTaskCatalog(
            attached = true,
            projects = listOf(
                project("studio", "app", "github.com/acme/app"), project("studio", "notes", null), project("laptop", "web", "github.com/acme/web"),
                project("studio", "old", "github.com/acme/old", isArchived = true),
            ),
        )
        assertEquals(listOf(CloudStartProject("app", "app", "github.com/acme/app")), cloudStartProjects(catalog, "studio"))
    }

    @Test
    fun everyCodeOfAStartHasWordsInBothLanguages() {
        val korean = CloudStartStrings(Locale.KOREA)
        val forms = CloudStartGolden.cases("forms").map { CloudStartForm.of(it.getJSONObject("expect").getJSONObject("data")) }
        val problems = forms.filter { it.problem != null }.distinctBy { it.problem }
        assertEquals(setOf("no_account", "account_gone", "account_closed", "model_gone", "effort_gone"), problems.map { it.problem }.toSet())
        problems.forEach { assertNotEquals(it.problem, strings.problem(it), korean.problem(it)) }
        val unknown = strings.access("a code nobody knows", "Devin")
        for (code in listOf("accessible", "reauth_or_install_needed", "sso_authorization_required", "org_mismatch_or_restricted", "no_github_remote",
            "branch_not_on_remote", "scratch_only")) {
            assertNotEquals(code, unknown, strings.access(code, "Devin"))
            assertNotEquals(code, strings.access(code, "Devin"), korean.access(code, "Devin"))
        }
        for (code in listOf("secret_in_message", "message_too_long", "not_checked")) {
            assertNotEquals(code, strings.notice(CloudStartNotice.Refused("another")), strings.notice(CloudStartNotice.Refused(code)))
        }
    }

    @Test
    fun theLibraryAnswersTheSharedCases() {
        assumeTrue("this build has no Rust library", DirectCloudAgentsUniFfi.isAvailable("""{"cloudAgents":true}"""))
        fun check(answer: String, case: JSONObject) {
            val root = JSONObject(answer)
            val expect = case.getJSONObject("expect")
            assertEquals(case.optString("name"), CloudStartGolden.plain(expect.opt("data")), CloudStartGolden.plain(root.opt("data")))
            assertEquals(case.optString("name"), expect.opt("error"), root.optJSONObject("error")?.getString("code"))
        }
        for (case in CloudStartGolden.cases("forms")) {
            check(DirectCloudAgentsUniFfi.startForm(CloudStartGolden.overview(case.getString("overview")).toString(), case.get("input").toString()), case)
        }
        for (case in CloudStartGolden.cases("starts")) {
            check(DirectCloudAgentsUniFfi.startRequest(CloudStartGolden.overview(case.getString("overview")).toString(), case.get("step").toString()), case)
        }
        for (case in CloudStartGolden.cases("preflights", CloudStartGolden.agents)) {
            check(DirectCloudAgentsUniFfi.projectPreflight(case.get("result").toString()), case)
        }
        for (case in CloudStartGolden.cases("retries")) {
            val held = CloudStartGolden.plain(case.opt("held")) as String?
            assertEquals("$case", case.getString("expect"), DirectCloudAgentsUniFfi.startRetry(held, case.getBoolean("isSame")))
        }
    }
}

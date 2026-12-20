package si.goat.mobile

import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.scheduledtasks.ScheduleMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskEditorCatalog
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskEnvironmentCatalog
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelOption
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskProjectOption
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWebhookSecretRotation
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskEditorViewModel
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settings.scheduledtasks.WebhookSignatureConfig

/**
 * Pass-14 R14-B10 to B13 (RN #6416): the scheduled-task editor on a GOAT 2 host.
 * RN: ScheduledTaskContextSections.tsx fixedRunContext, SettingsScheduledTasksRouteScreen.tsx:594-597,797-813,
 * 1026-1043,1051-1200, WebhookSecretOnceSheet.tsx.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F6ScheduledTaskHostTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(dispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private val project = ScheduledTaskProjectOption(
        id = "proj-goat", environmentId = "env-host", title = "goat", workspaceRoot = "/w/goat",
        defaultModelSelection = ScheduledTaskModelSelection("codex", "gpt-5"),
    )
    private val signed = ScheduledTaskSchedule.Webhook(signature = WebhookSignatureConfig("x-hub-signature-256", "hex", "sha256="))
    private fun task(id: String, schedule: ScheduledTaskSchedule) = ScheduledTaskRecord(
        id = id, environmentId = "env-host", title = id, prompt = "Do it", enabled = true, schedule = schedule,
        projectId = "proj-goat", webhookUrl = if (schedule is ScheduledTaskSchedule.Webhook) "https://h/webhooks/$id/tok" else null,
    )

    private inner class Host(goat2: Boolean) : SettingsSuiteService by UnconfiguredSettingsSuiteService() {
        val catalog = ScheduledTaskEditorCatalog(
            environments = listOf(
                ScheduledTaskEnvironmentCatalog(
                    environmentId = "env-host", label = "Host", goat2Host = goat2, mobileRoutineCrud = true, settingsWrite = true, projects = listOf(project),
                    models = listOf(ScheduledTaskModelOption("Codex", ScheduledTaskModelSelection("codex", "gpt-5"), "GPT-5", true)),
                ),
            ),
            tasks = listOf(
                task("signed", signed),
                task("unsigned", ScheduledTaskSchedule.Webhook()),
                task("timer", ScheduledTaskSchedule.FixedTime("09:00", listOf(1, 2, 3, 4, 5))),
            ),
        )
        val upserts = mutableListOf<ScheduledTaskUpsertRequest>()
        val tokenRotations = mutableListOf<String>()
        val secretRotations = mutableListOf<String>()
        var secretReply: M4CResult<ScheduledTaskWebhookSecretRotation> =
            M4CResult.Success(ScheduledTaskWebhookSecretRotation(webhookSecretOnce = "whsec_once", secretAlreadyRevealed = false))

        override suspend fun loadScheduledTaskEditorData(): M4CResult<ScheduledTaskEditorCatalog> = M4CResult.Success(catalog)
        override suspend fun upsertScheduledTask(environmentId: String, input: ScheduledTaskUpsertRequest): M4CResult<ScheduledTaskRecord> {
            upserts += input
            return M4CResult.Success(catalog.tasks.first { it.id == input.id })
        }
        override suspend fun rotateScheduledTaskWebhookToken(environmentId: String, taskId: String): M4CResult<ScheduledTaskRecord> {
            tokenRotations += taskId
            return M4CResult.Success(catalog.tasks.first { it.id == taskId })
        }
        override suspend fun rotateScheduledTaskWebhookSecret(environmentId: String, taskId: String): M4CResult<ScheduledTaskWebhookSecretRotation> {
            secretRotations += taskId
            return secretReply
        }
    }

    @Test
    fun aGoat2HostFixesTheRunContextAndOffersNoWebhookOnCreate() = runTest(dispatcher) {
        val vm = SettingsScheduledTaskEditorViewModel(Host(goat2 = true))
        vm.openNew()
        advanceUntilIdle()
        val state = vm.uiState.value
        assertTrue(state.fixedRunContext)
        assertEquals(listOf(ScheduleMode.FIXED_TIME, ScheduleMode.INTERVAL), state.scheduleModes)
        assertFalse(state.webhookReadOnly)

        val other = SettingsScheduledTaskEditorViewModel(Host(goat2 = false))
        other.openNew()
        advanceUntilIdle()
        assertFalse(other.uiState.value.fixedRunContext)
        assertEquals(ScheduleMode.entries, other.uiState.value.scheduleModes)
    }

    @Test
    fun anExistingWebhookOnAGoat2HostIsReadOnly() = runTest(dispatcher) {
        val host = Host(goat2 = true)
        val vm = SettingsScheduledTaskEditorViewModel(host)
        vm.openEdit("signed", "env-host")
        advanceUntilIdle()
        val state = vm.uiState.value
        assertTrue(state.webhookReadOnly)
        assertEquals(listOf(ScheduleMode.WEBHOOK), state.scheduleModes)
        assertFalse(state.canSave)
        vm.save()
        advanceUntilIdle()
        assertTrue(host.upserts.isEmpty())

        val timer = SettingsScheduledTaskEditorViewModel(host)
        timer.openEdit("timer", "env-host")
        advanceUntilIdle()
        assertFalse(timer.uiState.value.webhookReadOnly)
        assertEquals(listOf(ScheduleMode.FIXED_TIME, ScheduleMode.INTERVAL), timer.uiState.value.scheduleModes)
        assertTrue(timer.uiState.value.canSave)
    }

    @Test
    fun aSignedWebhookOnAGoat2HostRotatesItsSigningSecretAndShowsItOnce() = runTest(dispatcher) {
        val host = Host(goat2 = true)
        val vm = SettingsScheduledTaskEditorViewModel(host)
        vm.openEdit("signed", "env-host")
        advanceUntilIdle()
        assertTrue(vm.uiState.value.canRotateWebhook)
        vm.requestRotateWebhook()
        vm.confirmRotateWebhook()
        advanceUntilIdle()
        assertEquals(listOf("signed"), host.secretRotations)
        assertTrue(host.tokenRotations.isEmpty())
        assertEquals("whsec_once", vm.uiState.value.webhookSecretOnce)
        vm.dismissWebhookSecret()
        assertNull(vm.uiState.value.webhookSecretOnce)

        host.secretReply = M4CResult.Success(ScheduledTaskWebhookSecretRotation(webhookSecretOnce = null, secretAlreadyRevealed = true))
        vm.requestRotateWebhook()
        vm.confirmRotateWebhook()
        advanceUntilIdle()
        assertNull(vm.uiState.value.webhookSecretOnce)
        assertTrue(vm.uiState.value.secretAlreadyRevealed)

        host.secretReply = M4CResult.Failure(M4CServiceError.ValidationFailed("Signing is off."))
        vm.requestRotateWebhook()
        vm.confirmRotateWebhook()
        advanceUntilIdle()
        val alert = vm.uiState.value.alertDialog!!
        assertEquals("Could not rotate signing secret", alert.title)
        assertEquals("Signing is off.", alert.message)
        assertFalse(vm.uiState.value.secretAlreadyRevealed)
    }

    @Test
    fun anUnsignedWebhookOnAGoat2HostHasNoRotation() = runTest(dispatcher) {
        val host = Host(goat2 = true)
        val vm = SettingsScheduledTaskEditorViewModel(host)
        vm.openEdit("unsigned", "env-host")
        advanceUntilIdle()
        assertFalse(vm.uiState.value.canRotateWebhook)
        vm.requestRotateWebhook()
        vm.confirmRotateWebhook()
        advanceUntilIdle()
        assertTrue(host.secretRotations.isEmpty() && host.tokenRotations.isEmpty())
    }

    @Test
    fun otherHostsKeepUrlRotation() = runTest(dispatcher) {
        val host = Host(goat2 = false)
        val vm = SettingsScheduledTaskEditorViewModel(host)
        vm.openEdit("unsigned", "env-host")
        advanceUntilIdle()
        assertTrue(vm.uiState.value.canRotateWebhook)
        vm.requestRotateWebhook()
        vm.confirmRotateWebhook()
        advanceUntilIdle()
        assertEquals(listOf("unsigned"), host.tokenRotations)
        assertTrue(host.secretRotations.isEmpty())
    }

    @Test
    fun secretRotationFailsClosedWithoutAServiceAndPreviewShowsASecret() = runTest(dispatcher) {
        val unattached = UnconfiguredSettingsSuiteService().rotateScheduledTaskWebhookSecret("env-studio", "task-webhook-triage")
        assertTrue(unattached is M4CResult.Failure && unattached.error is M4CServiceError.CoreBindingNotAttached)
        val preview = PreviewSettingsSuiteService().rotateScheduledTaskWebhookSecret("env-studio", "task-webhook-triage")
        assertTrue(preview is M4CResult.Success && !preview.value.webhookSecretOnce.isNullOrBlank())
    }

    @Test
    fun rotationRequiresAConfirmedRequestAndAnExactMachine() = runTest(dispatcher) {
        val host = Host(true)
        val vm = SettingsScheduledTaskEditorViewModel(host)
        vm.openEdit("signed", "other")
        advanceUntilIdle()
        assertTrue(vm.uiState.value.taskMissing)
        vm.openEdit("signed", "env-host")
        advanceUntilIdle()
        vm.confirmRotateWebhook()
        advanceUntilIdle()
        assertTrue(host.secretRotations.isEmpty())
        vm.requestRotateWebhook()
        vm.confirmRotateWebhook()
        vm.openEdit("timer")
        advanceUntilIdle()
        assertNull(vm.uiState.value.webhookSecretOnce)
        assertFalse(vm.uiState.value.rotatingWebhook)
    }

    @Test
    fun pairedEditsMustPreserveConcurrentHostChanges() = runTest(dispatcher) {
        val svc = PreviewSettingsSuiteService()
        val vm = SettingsScheduledTaskEditorViewModel(svc)
        vm.openEdit("task-daily-checks", "env-studio")
        advanceUntilIdle()
        val other = SettingsScheduledTaskEditorViewModel(svc)
        other.openEdit("task-daily-checks", "env-studio")
        advanceUntilIdle()
        other.updateDraft { it.copy(enabled = false, prompt = "Changed elsewhere") }
        other.save()
        advanceUntilIdle()
        vm.updateDraft { it.copy(title = "Renamed") }
        vm.save()
        advanceUntilIdle()
        val saved = vm.uiState.value.draft!!
        assertEquals("Renamed", saved.title)
        assertFalse(saved.enabled)
        assertEquals("Changed elsewhere", saved.prompt)
    }

    @Test
    fun theTenNewStringsAreInBothCatalogs() {
        val res = listOf(File("src/main/res"), File("app/src/main/res")).first { it.isDirectory }
        val ios = listOf(File("../../mobile-ios/Resources/Localizable.xcstrings"), File("../mobile-ios/Resources/Localizable.xcstrings"))
            .first { it.isFile }.readText()
        val keys = listOf(
            "scheduled_tasks_webhook_signing_secret_title", "scheduled_tasks_webhook_secret_once_warning", "scheduled_tasks_copy_secret",
            "scheduled_tasks_rotate_signing_secret", "scheduled_tasks_rotate_signing_secret_title", "scheduled_tasks_rotate_signing_secret_detail",
            "scheduled_tasks_rotate_signing_secret_failed", "scheduled_tasks_rotate_signing_secret_already_revealed",
            "scheduled_tasks_fixed_context_note", "scheduled_tasks_webhook_schedule_read_only",
        )
        for (dir in listOf("values", "values-de", "values-es", "values-fr", "values-ja", "values-ko", "values-pt-rBR", "values-ru", "values-zh")) {
            val xml = File(res, "$dir/strings.xml").readText()
            keys.forEach { assertTrue("$dir lacks $it", xml.contains("name=\"$it\"")) }
        }
        keys.forEach { assertTrue("iOS lacks $it", ios.contains("\"$it\"")) }
        assertTrue(File(res, "values-ko/strings.xml").readText().contains("서명 비밀값 교체"))
    }
}

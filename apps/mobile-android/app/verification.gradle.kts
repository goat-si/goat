import java.util.zip.ZipFile

// Aggregate alias so `./gradlew :app:testDebugUnitTest` runs unit tests across every channel flavor.
tasks.register("testDebugUnitTest") {
    group = "verification"
    description = "Runs debug unit tests across preview, dev, devCutover, and production flavors."
    dependsOn(
        "testPreviewDebugUnitTest",
        "testDevDebugUnitTest",
        "testDevCutoverDebugUnitTest",
        "testProductionDebugUnitTest",
        "contactSheetPreviewDebug",
    )
}

// The headless contact sheet and other app-driving Robolectric tests under
// src/testPreviewDebug/.../contactsheet run without the Compose test rule, so they depend on Compose's
// process-wide recomposer getting frames. After other Compose tests in the same JVM it can stop getting
// them under Robolectric, and clicks no longer recompose. These tests therefore run in their own task,
// one fresh JVM per test class, and the regular preview debug unit-test task skips them.
// The shared component gallery and its semantics test (src/testPreviewDebug/.../gallery) host Compose
// the same way, so they run in that task too.
val contactSheetTestPatterns = listOf(
    "si.goat.mobile.contactsheet.*",
    "si.goat.mobile.gallery.*",
)
// Robolectric tests that drive Compose without the Compose test rule or a per-test Recomposer depend
// on Compose's process-wide AndroidUiDispatcher/Choreographer. Across 2,200+ tests spanning SDK
// 30/32/33/34/35 sandboxes in one JVM, a dropped frame or sandbox transition leaves that dispatcher
// wedged so later Compose tests never recompose. Run these classes with one JVM per class automatically
// as part of test<Variant>UnitTest (unless a CLI --tests filter targets specific tests directly).
val isolatedComposeRobolectricPatterns = listOf(
    "si.goat.mobile.Beta14HundredMachineCpuRamTest",
    "si.goat.mobile.Beta15PrBoardBotParityTest",
    "si.goat.mobile.Beta16BotsThreadsListTest",
    "si.goat.mobile.Beta17BootPerfHapticsTest",
    "si.goat.mobile.Beta17DetailP0WorktreeAutoTest",
    "si.goat.mobile.Beta17GateScriptNestedSubthreadsTest",
    "si.goat.mobile.features.bots.chat.Beta17BotChatCleanViewTest",
    "si.goat.mobile.features.richcontent.livehtml.Beta17HtmlRenderLiveFlashTest",
    "si.goat.mobile.Beta18iOSParityBoardLiveQaNestedTest",
    "si.goat.mobile.Beta19BoardHistoryUsagePtrTest",
    "si.goat.mobile.Beta19BotsDeferredFilesTest",
    "si.goat.mobile.Beta19ProdOverridesSettingsTest",
    "si.goat.mobile.Beta19SubagentVsSubthreadTest",
    "si.goat.mobile.Beta20DeadRpcsRecoveryGroupsTest",
    "si.goat.mobile.Beta20SubagentRnParityTest",
    "si.goat.mobile.Beta21BotsFullParityTest",
    "si.goat.mobile.Beta21BotsWiringTest",
    "si.goat.mobile.Beta21ComposerBannersSlashBgWorkTest",
    "si.goat.mobile.Beta21IntegratorWiringTest",
    "si.goat.mobile.Beta21LiveVoiceParityTest",
    "si.goat.mobile.Beta21NewTaskScreensTest",
    "si.goat.mobile.Beta21DarkChromeTest",
    "si.goat.mobile.Beta21PullRequestsParityTest",
    "si.goat.mobile.Beta21ThreadDetailWiringTest",
    "si.goat.mobile.Beta22BotsAndNotesTest",
    "si.goat.mobile.Beta22GhosttyTerminalTest",
    "si.goat.mobile.Beta23BotsVoiceTest",
    "si.goat.mobile.Beta23MarkdownMathMermaidTest",
    "si.goat.mobile.Beta23MarkdownRenderTest",
    "si.goat.mobile.Beta23NewTaskPushTerminalChromeTest",
    "si.goat.mobile.Beta23Perf20HostAndCoreTest",
    "si.goat.mobile.Beta23PrPerfSettingsTest",
    "si.goat.mobile.Beta23ThreadsTopCollapseParityTest",
    "si.goat.mobile.Beta24PushNotesPairingRemoteBranchTest",
    "si.goat.mobile.Beta25IntegrationWiringTest",
    "si.goat.mobile.Beta25LiveVoiceWebRTCTest",
    "si.goat.mobile.features.bots.face.BotFaceComposeTest",
    "si.goat.mobile.features.devtools.diff.Beta18DiffLiveSubsWidgetVisTest",
    "si.goat.mobile.features.liveview.Beta18DevicePreviewTest",
    "si.goat.mobile.features.voiceinput.Beta18LiveVoiceV2Test",
    "si.goat.mobile.LiveTF3AndroidGoatBotParityTest",
    "si.goat.mobile.Wave12FHeadlessEvidenceRenderTest",
    "si.goat.mobile.Wave12GDecisionHistoryTest",
    "si.goat.mobile.Wave12GFinalReviewUiTest",
    "si.goat.mobile.Wave12GQrApprovalLauncherUiTest",
    "si.goat.mobile.Wave12GRoundTwoCardTest",
    "si.goat.mobile.features.pairing.FirstConnectionFaceTest",
    "si.goat.mobile.features.richcontent.genui.card.GenUiCardInteractionsRobolectricTest",
    "si.goat.mobile.features.richcontent.genui.card.GenUiCardSurfaceRobolectricTest",
    "si.goat.mobile.features.usage.UsageAccountScreenTest",
    "si.goat.mobile.features.usage.UsageFleetControlsTest",
    "si.goat.mobile.parity4.Wave11FParity4N5203Test",
    "si.goat.mobile.parity4.Wave11FParity4N5205Test",
    "si.goat.mobile.parity6.Wave11FParity6N7403Test",
    "si.goat.mobile.parity6.Wave11FParity6N7404Test",
    "si.goat.mobile.ui.features.Wave2BSheetsComposeTest",
    "si.goat.mobile.ui.features.inbox.InboxCardInteractionTest",
    "si.goat.mobile.ui.features.threads.ThreadsKeyboardSelectionTest",
    "si.goat.mobile.wave11fmount.Wave11FMountRobolectricTest",
)
val hasCliTestFilter = gradle.startParameter.taskRequests.any { req ->
    req.args.any { it == "--tests" || it.startsWith("--tests=") }
}
val isolatedComposeUnitTestVariants = listOf("PreviewDebug", "DevDebug", "DevCutoverDebug", "ProductionDebug")

tasks.withType<Test>().configureEach {
    // 2,200+ Robolectric tests across SDK 34/35 exceed Gradle's default 512 MB test worker heap.
    maxHeapSize = "2g"
    if (name == "testPreviewDebugUnitTest") {
        contactSheetTestPatterns.forEach { filter.excludeTestsMatching(it) }
    }
    if (!hasCliTestFilter && name in isolatedComposeUnitTestVariants.map { "test${it}UnitTest" }) {
        isolatedComposeRobolectricPatterns.forEach { filter.excludeTestsMatching(it) }
    }
}
afterEvaluate {
    val previewDebugUnitTest = tasks.named<Test>("testPreviewDebugUnitTest")
    tasks.register<Test>("contactSheetPreviewDebug") {
        group = "verification"
        description = "Runs the headless contact sheet walk (preview debug) with one JVM per test class."
        testClassesDirs = previewDebugUnitTest.get().testClassesDirs
        classpath = previewDebugUnitTest.get().classpath
        contactSheetTestPatterns.forEach { filter.includeTestsMatching(it) }
        forkEvery = 1
        outputs.upToDateWhen { false }
    }

    isolatedComposeUnitTestVariants.forEach { variant ->
        val baseTaskName = "test${variant}UnitTest"
        val baseTask = tasks.findByName(baseTaskName) as? Test ?: return@forEach
        val baseDeps = baseTask.taskDependencies.getDependencies(baseTask).toSet()
        val isolatedTaskName = "test${variant}ComposeUnitTest"
        val isolatedTask = tasks.register<Test>(isolatedTaskName) {
            group = "verification"
            description = "Runs Robolectric Compose tests for $variant with one fresh JVM per test class."
            dependsOn(baseDeps)
            testClassesDirs = baseTask.testClassesDirs
            classpath = baseTask.classpath
            systemProperties(baseTask.systemProperties)
            // AGP opens the java.base packages Robolectric needs here, for example to close a file from a content provider.
            jvmArgs(baseTask.jvmArgs.orEmpty())
            maxHeapSize = "1g"
            maxParallelForks = 2
            forkEvery = 1
            filter.isFailOnNoMatchingTests = false
            isolatedComposeRobolectricPatterns.forEach { filter.includeTestsMatching(it) }
        }
        if (!hasCliTestFilter) {
            baseTask.dependsOn(isolatedTask)
        }
    }
}

// The debug-only demo launch (src/debug/java/si/goat/mobile/DemoLaunch.kt) must leave no trace in
// release: neither the launch extra nor the preview fixtures it boots on may reach a minified APK or bundle.
val demoOnlyReleaseStrings = listOf(
    "si.goat.mobile.DEMO",
    "@android-builder",
    "Android Compose build & verification bot",
)

/** Fails when the code in an .apk (classes.dex) or .aab (base/dex/classes.dex) under [dir] names the demo launch. */
fun requireNoDemoLaunch(dir: File, extension: String) {
    val archives = dir.listFiles { file -> file.extension == extension }.orEmpty()
    require(archives.isNotEmpty()) { "No .$extension in $dir" }
    archives.forEach { archive ->
        ZipFile(archive).use { zip ->
            val dexEntries = zip.entries().asSequence()
                .filter { Regex("(.+/dex/)?classes\\d*\\.dex").matches(it.name) }
                .toList()
            require(dexEntries.isNotEmpty()) { "${archive.name} has no classes.dex" }
            dexEntries.forEach { entry ->
                val dexText = String(zip.getInputStream(entry).readBytes(), Charsets.ISO_8859_1)
                demoOnlyReleaseStrings.forEach { needle ->
                    require(!dexText.contains(needle)) {
                        "${archive.name}/${entry.name} contains the demo-only string '$needle'"
                    }
                }
            }
        }
    }
}

tasks.register("verifyPreviewReleaseExcludesDemoLaunch") {
    group = "verification"
    description = "Fails when the preview release APK carries the debug demo launch or its fixtures."
    dependsOn("assemblePreviewRelease")
    val apkDir = layout.buildDirectory.dir("outputs/apk/preview/release")
    doLast { requireNoDemoLaunch(apkDir.get().asFile, "apk") }
}

tasks.register("verifyProductionReleaseExcludesDemoLaunch") {
    group = "verification"
    description = "Fails when the Google Play bundle carries the debug demo launch or its fixtures."
    dependsOn("bundleProductionRelease")
    val bundleDir = layout.buildDirectory.dir("outputs/bundle/productionRelease")
    doLast { requireNoDemoLaunch(bundleDir.get().asFile, "aab") }
}
tasks.register("verifyProductionApkExcludesDemoLaunch") {
    group = "verification"
    description = "Fails when the production release APK carries the debug demo launch or its fixtures."
    dependsOn("assembleProductionRelease")
    val apkDir = layout.buildDirectory.dir("outputs/apk/production/release")
    doLast { requireNoDemoLaunch(apkDir.get().asFile, "apk") }
}
// Nobody has to remember it: building the bundle or the APK runs the check, and one that fails it fails the build.
tasks.matching { it.name == "bundleProductionRelease" }.configureEach { finalizedBy("verifyProductionReleaseExcludesDemoLaunch") }
tasks.matching { it.name == "assembleProductionRelease" }.configureEach { finalizedBy("verifyProductionApkExcludesDemoLaunch") }


val explicitVersionCode = extra["goatExplicitVersionCode"] as Int?
// Guard M5 production cutover releases against accidentally shipping default versionCode=1.
tasks.matching { it.name == "assembleProductionRelease" || it.name == "bundleProductionRelease" }
    .configureEach {
        doFirst {
            require(explicitVersionCode != null && explicitVersionCode > 1) {
                "Production release builds require an explicit monotonic goatMobileVersionCode / " +
                    "GOAT_MOBILE_BUILD_NUMBER > 1 exceeding the highest shipped RN versionCode."
            }
        }
    }


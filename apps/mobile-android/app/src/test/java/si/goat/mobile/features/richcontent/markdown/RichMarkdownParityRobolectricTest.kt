package si.goat.mobile.features.richcontent.markdown

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.unit.dp
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RichMarkdownParityRobolectricTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private val stubHost = object : GoatRichContentHost {}

    private fun makeNavigator(registerThreadFile: Boolean): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            if (registerThreadFile) {
                register(GoatRouteName.ThreadFile) { _ -> }
            }
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    @Test
    fun mathFenceAndDisplayMathRenderAsMathNodesNotPlainParagraphOrCode() {
        val blocks = parseRichBlocks("$$\n\\frac{1}{2}\n$$")
        assertTrue(
            "Display $$...$$ math must not stay a plain Paragraph",
            blocks.none { it is RichBlock.Paragraph },
        )

        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(360.dp)) {
                            RichMarkdownDocument("```math\n\\frac{a}{b}\n```\n\n$$\n\\sqrt{x}\n$$")
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val descriptions = nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            assertTrue("Expected native math node for ```math fence, got $descriptions", descriptions.any { it == "Math expression: \\frac{a}{b}" })
            assertTrue("Expected native math node for $$...$$ display math, got $descriptions", descriptions.any { it == "Math expression: \\sqrt{x}" })
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun unsupportedMathAndMathDisabledFallBackToCodeBlock() {
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(360.dp)) {
                            RichMarkdownDocument(
                                markdown = "```math\n\\begin{tikzpicture}\\draw (0,0)--(1,1);\\end{tikzpicture}\n```",
                                mathRenderingEnabled = true,
                            )
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val descriptions = nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            val texts = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            assertFalse("Unsupported LaTeX must fall back to code block, not native math", descriptions.any { it.startsWith("Math expression:") })
            assertTrue("Fallback code block must display 'Math' frame label, got $texts", texts.any { it == "Math" })
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun mathRenderingDisabledAndStreamingUnclosedMathFenceUseCodeFallback() {
        val navigator = makeNavigator(registerThreadFile = false)
        val scopeMathOff = RichContentScope(
            host = stubHost,
            environmentId = "env-1",
            threadId = "thr-1",
            machineLabel = "Mac",
            mathRenderingEnabled = false,
        )
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ProvideRichContent(scopeMathOff) {
                            Box(Modifier.width(360.dp)) {
                                RichMarkdownDocument("```math\n\\frac{1}{2}\n```")
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val descriptions = nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            val texts = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            assertFalse("Math off must not render native math", descriptions.any { it.startsWith("Math expression:") })
            assertTrue("Math off must show 'Math' code block frame", texts.any { it == "Math" })
        } finally {
            controller.pause().stop().destroy()
        }

        val streamingController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = streamingController.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(360.dp)) {
                            RichMarkdownDocument("```math\n\\frac{1}{2}", streaming = true)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val descriptions = nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            assertFalse("Streaming unclosed math fence must stay code until closed", descriptions.any { it.startsWith("Math expression:") })
        } finally {
            streamingController.pause().stop().destroy()
        }
    }

    @Test
    fun detailsFoldStartsCollapsedWithTalkBackStateAndTogglesOpenOnClick() {
        val markdown = "<details>\n<summary>Build details</summary>\n\nSecret inner paragraph\n</details>"
        val blocks = parseRichBlocks(markdown)
        assertTrue("Details block must not parse as plain Paragraph", blocks.none { it is RichBlock.Paragraph })

        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(360.dp)) {
                            RichMarkdownDocument(markdown)
                        }
                    }
                }
            }
            val initialNodes = collectSemanticsNodes(activity.window.decorView)
            val toggle = initialNodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Button &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Build details" }
            }
            assertNotNull("Expected collapsible summary button for <details>", toggle)
            assertEquals("Collapsed", toggle!!.config.getOrNull(SemanticsProperties.StateDescription))
            assertFalse(
                "Collapsed details body must not be visible initially",
                initialNodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text.contains("Secret inner paragraph") }
                },
            )

            toggle.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
        } finally {
            controller.pause().stop().destroy()
        }

        // Verify controlled toggle callback and expanded state rendering deterministically without
        // relying on Robolectric's shared Compose Choreographer across destroyed activities.
        var expanded = false
        val controlledController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controlledController.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    Box(Modifier.width(360.dp)) {
                        MarkdownDetailsFoldView(
                            summary = "Build details",
                            expanded = expanded,
                            onToggle = { expanded = !expanded },
                        ) {
                            androidx.compose.material3.Text("Secret inner paragraph")
                        }
                    }
                }
            }
            val collapsedNodes = collectSemanticsNodes(activity.window.decorView)
            val button = collapsedNodes.first { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Button &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Build details" }
            }
            assertEquals("Collapsed", button.config.getOrNull(SemanticsProperties.StateDescription))
            button.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
            assertTrue("Clicking fold header must toggle expanded state to true", expanded)
        } finally {
            controlledController.pause().stop().destroy()
        }

        val expandedController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = expandedController.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    Box(Modifier.width(360.dp)) {
                        MarkdownDetailsFoldView(
                            summary = "Build details",
                            expanded = true,
                            onToggle = { expanded = !expanded },
                        ) {
                            androidx.compose.material3.Text("Secret inner paragraph")
                        }
                    }
                }
            }
            val expandedNodes = collectSemanticsNodes(activity.window.decorView)
            val expandedToggle = expandedNodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Button &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Build details" }
            }
            assertEquals("Expanded", expandedToggle?.config?.getOrNull(SemanticsProperties.StateDescription))
            assertTrue(
                "Expanded details body must become visible",
                expandedNodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text.contains("Secret inner paragraph") }
                },
            )
            expandedToggle!!.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
            assertFalse("Clicking expanded fold header must toggle expanded state to false", expanded)
        } finally {
            expandedController.pause().stop().destroy()
        }
    }

    @Test
    fun detailsWithOpenAttributeStartsExpandedAndDefaultsMissingSummaryToDetails() {
        val markdown = "<details open>\n\nVisible immediately\n</details>"
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(360.dp)) {
                            RichMarkdownDocument(markdown)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val toggle = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Button &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Details" }
            }
            assertNotNull("Missing summary must default to 'Details'", toggle)
            assertEquals("Expanded", toggle!!.config.getOrNull(SemanticsProperties.StateDescription))
            assertTrue(
                nodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text.contains("Visible immediately") }
                },
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun artifactTemplateDirectiveRendersCardWithRnCopyAndOptionalUseButton() {
        val markdown =
            """
            ::artifact-template{skill_name="artifact-template-hello-world" skill_directory="/Users/test/.codex/skills/artifact-template-hello-world" display_name="Hello World" artifact_kind="document"}
            """.trimIndent()
        val blocks = parseRichBlocks(markdown)
        assertTrue("artifact-template must not parse as plain Paragraph", blocks.none { it is RichBlock.Paragraph })

        val navigator = makeNavigator(registerThreadFile = false)
        // 1. Without callback: button hidden.
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(360.dp)) {
                            RichMarkdownDocument(markdown)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val allText = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            assertTrue("Expected card title 'Hello World', got $allText", allText.any { it == "Hello World" })
            assertTrue("Expected subtitle 'Document template', got $allText", allText.any { it == "Document template" })
            assertFalse("Use template button must stay hidden when callback is null", allText.any { it == "Use template" })
        } finally {
            controller.pause().stop().destroy()
        }

        // 2. With callback in RichContentScope: button shown with RN copy & TalkBack label and invokes callback.
        var usedTemplate: CodexArtifactTemplate? = null
        val scope = RichContentScope(
            host = stubHost,
            environmentId = "env-1",
            threadId = "thr-1",
            machineLabel = "Mac",
            onUseArtifactTemplate = { usedTemplate = it },
        )
        val withCallbackController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = withCallbackController.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ProvideRichContent(scope) {
                            Box(Modifier.width(360.dp)) {
                                RichMarkdownDocument(markdown)
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val useButton = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Role) == Role.Button &&
                    node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Use Hello World template" }
            }
            assertNotNull("Expected Use template button with RN accessibility label", useButton)
            useButton!!.config.getOrNull(SemanticsActions.OnClick)!!.action!!.invoke()
            assertEquals("artifact-template-hello-world", usedTemplate?.skillName)
            assertEquals(CodexArtifactTemplateKind.DOCUMENT, usedTemplate?.artifactKind)
        } finally {
            withCallbackController.pause().stop().destroy()
        }
    }

    @Test
    fun richContentScopeExposesOnVisualFollowUpCallback() {
        val fieldNames = RichContentScope::class.java.declaredFields.map { it.name }
        assertTrue(
            "RichContentScope must declare onVisualFollowUp; found $fieldNames",
            "onVisualFollowUp" in fieldNames,
        )
        val defaultScope = RichContentScope(stubHost, "env-1", "thr-1", "Mac")
        assertNull("onVisualFollowUp must default to null", defaultScope.onVisualFollowUp)

        var receivedPrompt: String? = null
        var receivedTitle: String? = null
        val callbackScope = defaultScope.copy(
            onVisualFollowUp = { prompt, title ->
                receivedPrompt = prompt
                receivedTitle = title
            },
        )
        callbackScope.onVisualFollowUp?.invoke("Explain spike", "Latency")
        assertEquals("Explain spike", receivedPrompt)
        assertEquals("Latency", receivedTitle)
    }

    @Test
    fun fileLinkIsClickableAndNavigatesToThreadFileOnlyWhenRouteRegisteredAndThreadPresent() {
        val registeredNav = makeNavigator(registerThreadFile = true)
        val scopeWithThread = RichContentScope(
            host = stubHost,
            environmentId = "env-1",
            threadId = "thr-42",
            machineLabel = "Mac Studio",
        )
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides registeredNav) {
                        ProvideRichContent(scopeWithThread) {
                            Box(Modifier.width(360.dp)) {
                                RichMarkdownDocument("Open [app](file:///repo/src/app.ts#L10-L20)")
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val annotated = nodes
                .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }
                .firstOrNull { it.text.contains("Open app") }
            assertNotNull("Expected rendered text 'Open app'", annotated)
            val clickableLinks = annotated!!.getLinkAnnotations(0, annotated.length)
                .map { it.item }
                .filterIsInstance<LinkAnnotation.Clickable>()
            assertEquals("File link must be clickable when ThreadFile is registered and scope has thread", 1, clickableLinks.size)
            clickableLinks.single().linkInteractionListener?.onClick(clickableLinks.single())
            assertEquals(
                GoatRoute.ThreadFile(
                    scope = GoatFilesScope(environmentId = "env-1", threadId = "thr-42"),
                    path = listOf("", "repo", "src", "app.ts"),
                    line = 10,
                ),
                registeredNav.topRoute,
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun fileLinkStaysPlainTextWhenRouteUnregisteredOrScopeHasNoThread() {
        // Case A: ThreadFile route NOT registered (current trunk state) -> plain text.
        val unregisteredNav = makeNavigator(registerThreadFile = false)
        val scopeWithThread = RichContentScope(stubHost, "env-1", "thr-42", "Mac Studio")
        assertFileLinkIsPlainText(unregisteredNav, scopeWithThread)

        // Case B: ThreadFile route registered, but scope has threadId = null (e.g. artifact viewer) -> plain text.
        val registeredNav = makeNavigator(registerThreadFile = true)
        val scopeWithoutThread = RichContentScope(stubHost, "env-1", threadId = null, "Mac Studio")
        assertFileLinkIsPlainText(registeredNav, scopeWithoutThread)
    }

    private fun assertFileLinkIsPlainText(navigator: GoatNavigator, scope: RichContentScope) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        ProvideRichContent(scope) {
                            Box(Modifier.width(360.dp)) {
                                RichMarkdownDocument("Open [app](src/app.ts#L10)")
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val annotated = nodes
                .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }
                .firstOrNull { it.text.contains("Open app") }
            assertNotNull("Expected rendered plain text 'Open app'", annotated)
            val clickableLinks = annotated!!.getLinkAnnotations(0, annotated.length)
            assertTrue("File link must stay plain text when gated off, got $clickableLinks", clickableLinks.isEmpty())
            assertNull("Navigator stack must remain empty", navigator.topRoute)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun collectSemanticsNodes(root: View): List<SemanticsNode> {
        Snapshot.sendApplyNotifications()
        val looper = shadowOf(Looper.getMainLooper())
        repeat(6) {
            looper.idleFor(Duration.ofMillis(16))
            Snapshot.sendApplyNotifications()
        }
        looper.idle()
        return findComposeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }
}

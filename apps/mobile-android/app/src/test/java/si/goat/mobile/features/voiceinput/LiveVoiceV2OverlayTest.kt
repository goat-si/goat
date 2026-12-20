package si.goat.mobile.features.voiceinput

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.sp
import java.time.Duration
import kotlin.math.max
import kotlin.math.min
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.voiceinput.live.LiveV2ErrorCode
import si.goat.mobile.features.voiceinput.live.LiveV2Role
import si.goat.mobile.features.voiceinput.live.LiveVoiceByokProvider
import si.goat.mobile.features.voiceinput.live.LiveVoiceByokUiState
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2CaptionItem
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2Error
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2Overlay
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2OverlayTokens
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2UiSnapshot
import si.goat.mobile.features.voiceinput.live.resolveLiveVoiceStatusPalette
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatTokens

@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class LiveVoiceV2OverlayTest {

    private fun contrastRatio(foreground: Color, background: Color): Double {
        val fg = if (foreground.alpha < 1f) foreground.compositeOver(background) else foreground
        val l1 = fg.luminance().toDouble()
        val l2 = background.luminance().toDouble()
        return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)
    }

    private fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(250))

    private fun collectNodes(root: RootForTest): List<SemanticsNode> {
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return walk(root.semanticsOwner.rootSemanticsNode)
    }

    private fun nodeLabels(root: RootForTest): List<String> = collectNodes(root).flatMap { node ->
        buildList {
            node.config.getOrNull(SemanticsProperties.Text)?.forEach { add(it.text) }
            node.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { add(it) }
        }
    }

    private fun clickNode(root: RootForTest, label: String) {
        val target = collectNodes(root).first { node ->
            val texts = node.config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty()
            val descs = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            (label in texts || label in descs) && node.config.getOrNull(SemanticsActions.OnClick) != null
        }
        target.config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }

    @Test
    fun allOverlayTypographyStylesMeet12SpMinimumFloor() {
        val styles = listOf(
            "Title" to LiveVoiceV2OverlayTokens.TitleStyle,
            "Subtitle" to LiveVoiceV2OverlayTokens.SubtitleStyle,
            "StatusBadge" to LiveVoiceV2OverlayTokens.StatusBadgeStyle,
            "CaptionRole" to LiveVoiceV2OverlayTokens.CaptionRoleStyle,
            "CaptionBody" to LiveVoiceV2OverlayTokens.CaptionBodyStyle,
            "ControlLabel" to LiveVoiceV2OverlayTokens.ControlLabelStyle,
            "ProviderChip" to LiveVoiceV2OverlayTokens.ProviderChipStyle,
            "ErrorBody" to LiveVoiceV2OverlayTokens.ErrorBodyStyle,
        )
        styles.forEach { (name, style) ->
            assertTrue(
                "$name fontSize ${style.fontSize} must be >= 12.sp",
                style.fontSize >= 12.sp,
            )
        }
    }

    @Test
    fun allStateBadgesAndTextPairsMeetWcagAaInBothLightAndDarkThemes() {
        listOf("Light" to GoatTokens.LightColors, "Dark" to GoatTokens.DarkColors).forEach { (mode, tokens) ->
            // Primary card text & muted text on card surface
            assertTrue(
                "$mode foreground on card < 4.5:1",
                contrastRatio(tokens.foreground, tokens.card) >= 4.5,
            )
            assertTrue(
                "$mode muted on card < 4.5:1",
                contrastRatio(tokens.foregroundMuted, tokens.card) >= 4.5,
            )
            assertTrue(
                "$mode primary CTA contrast < 4.5:1",
                contrastRatio(tokens.onPrimary, tokens.primary) >= 4.5,
            )

            // Every session state's badge foreground on badge container (composited over card)
            LiveVoiceV2SessionState.entries.forEach { state ->
                val palette = resolveLiveVoiceStatusPalette(state, tokens)
                val effectiveBg = palette.container.compositeOver(tokens.card)
                val ratio = contrastRatio(palette.content, effectiveBg)
                assertTrue(
                    "$mode state=$state badge contrast $ratio < 4.5:1",
                    ratio >= 4.5,
                )
            }
        }
    }

    @Test
    fun overlayRendersSpeakingCaptionsBargeInMuteStopAndByokSelector() {
        var bargeInCalls = 0
        var muteCalls = 0
        var stopCalls = 0
        var selectedProvider: LiveVoiceByokProvider? = null

        val snapshot = LiveVoiceV2UiSnapshot(
            sessionState = LiveVoiceV2SessionState.SPEAKING,
            sessionId = "sess_ui_1",
            targetRef = "thread:thr_1",
            isMuted = false,
            inputLevel = 0.45f,
            captions = listOf(
                LiveVoiceV2CaptionItem(
                    turnId = "t1",
                    segmentId = "s1",
                    utteranceId = "u1",
                    role = LiveV2Role.USER,
                    text = "Check the release notes",
                    isFinal = true,
                    interrupted = false,
                    rev = 1,
                    firstSeq = 1,
                ),
                LiveVoiceV2CaptionItem(
                    turnId = "t1",
                    segmentId = "s2",
                    utteranceId = "u2",
                    role = LiveV2Role.ASSISTANT,
                    text = "Reading the release notes now.",
                    isFinal = false,
                    interrupted = false,
                    rev = 2,
                    firstSeq = 2,
                ),
            ),
            activeOutputGeneration = "gen-1",
            byok = LiveVoiceByokUiState(
                selectedProvider = LiveVoiceByokProvider.OPENAI,
                configuredLocalProviders = setOf(LiveVoiceByokProvider.OPENAI),
                maskedHints = mapOf(LiveVoiceByokProvider.OPENAI to "••••9876"),
            ),
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        lateinit var root: RootForTest
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = true) {
                    LiveVoiceV2Overlay(
                        snapshot = snapshot,
                        onStart = {},
                        onStop = { stopCalls++ },
                        onToggleMute = { muteCalls++ },
                        onBargeIn = { bargeInCalls++ },
                        onRetry = {},
                        onSelectByokProvider = { selectedProvider = it },
                        onSaveByokKey = { _, _ -> },
                        onRemoveByokKey = {},
                        initialShowByokSettings = true,
                    )
                }
            }
            idle()

            val labels = nodeLabels(root)
            assertTrue("Expected Speaking badge in $labels", labels.any { it.contains("Speaking") })
            assertTrue("Expected user caption in $labels", "Check the release notes" in labels)
            assertTrue("Expected assistant caption in $labels", "Reading the release notes now." in labels)
            assertTrue("Expected ElevenLabs chip in $labels", "ElevenLabs" in labels)
            assertTrue("Expected OpenAI chip in $labels", "OpenAI" in labels)
            assertTrue("Expected Gemini chip in $labels", "Gemini" in labels)
            assertTrue("Expected Grok chip in $labels", "Grok (xAI)" in labels)
            assertFalse("Must never leak raw secrets", labels.any { it.contains("sk-") })

            clickNode(root, "Interrupt")
            clickNode(root, "Mute")
            clickNode(root, "End")
            clickNode(root, "Grok (xAI)")

            assertEquals(1, bargeInCalls)
            assertEquals(1, muteCalls)
            assertEquals(1, stopCalls)
            assertEquals(LiveVoiceByokProvider.GROK, selectedProvider)
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }

    @Test
    fun overlayErrorStateExposesRetryAction() {
        var retried = 0
        val errorSnapshot = LiveVoiceV2UiSnapshot(
            sessionState = LiveVoiceV2SessionState.ERROR,
            error = LiveVoiceV2Error(
                code = LiveV2ErrorCode.HOST_OFFLINE,
                recoverable = true,
                detail = "Paired host is offline.",
            ),
        )
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        lateinit var root: RootForTest
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = false) {
                    LiveVoiceV2Overlay(
                        snapshot = errorSnapshot,
                        onStart = {},
                        onStop = {},
                        onToggleMute = {},
                        onBargeIn = {},
                        onRetry = { retried++ },
                        onSelectByokProvider = {},
                        onSaveByokKey = { _, _ -> },
                        onRemoveByokKey = {},
                    )
                }
            }
            idle()

            val labels = nodeLabels(root)
            assertTrue(labels.any { it.contains("Paired host is offline.") })
            clickNode(root, "Retry")
            assertEquals(1, retried)
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }
}

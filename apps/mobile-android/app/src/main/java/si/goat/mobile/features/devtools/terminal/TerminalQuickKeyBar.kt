package si.goat.mobile.features.devtools.terminal

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import java.lang.Character.UnicodeScript
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsAppearancePrefs
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation

/** RN PendingModifier (terminalInput.ts:3): META is cmd on a Mac and alt elsewhere. */
enum class TerminalModifier { CTRL, META }

enum class TerminalHostPlatform { MAC, LINUX, WINDOWS, UNKNOWN }

/** Sticky modifier rules of RN resolveModifiedTerminalInput (terminalInput.ts:73-97). */
object TerminalInputModifiers {
    private val CURSOR_KEY = Regex("^\u001B[\\[O]([ABCDHF])$")
    private val TILDE_KEY = Regex("^\u001B\\[([56])~$")
    private val WINDOWS_DRIVE = Regex("""^[A-Za-z]:[\\/]""")

    /** The bytes to send, or null when the chord means "paste the phone's clipboard". */
    fun resolve(data: String, modifier: TerminalModifier, platform: TerminalHostPlatform): String? {
        val pasteModifier = if (platform == TerminalHostPlatform.MAC) TerminalModifier.META else TerminalModifier.CTRL
        if (modifier == pasteModifier && data.equals("v", ignoreCase = true)) return null
        val parameter = if (modifier == TerminalModifier.CTRL) 5 else 3
        CURSOR_KEY.find(data)?.let { return "\u001B[1;$parameter" + it.groupValues[1] }
        TILDE_KEY.find(data)?.let { return "\u001B[" + it.groupValues[1] + ";$parameter~" }
        return when (modifier) {
            TerminalModifier.META -> "\u001B$data"
            TerminalModifier.CTRL -> data.firstOrNull()?.let(TerminalControlSequence::encodeCtrl) ?: data
        }
    }

    /** The host does not report its platform with a terminal, so its folder and then its name decide. */
    fun hostPlatform(cwd: String?, hostLabel: String?): TerminalHostPlatform {
        val folder = cwd.orEmpty()
        val label = hostLabel.orEmpty().lowercase()
        return when {
            folder.startsWith("/Users/") -> TerminalHostPlatform.MAC
            folder.startsWith("/home/") || folder == "/root" || folder.startsWith("/root/") -> TerminalHostPlatform.LINUX
            WINDOWS_DRIVE.containsMatchIn(folder) -> TerminalHostPlatform.WINDOWS
            "mac" in label || "darwin" in label -> TerminalHostPlatform.MAC
            "win" in label -> TerminalHostPlatform.WINDOWS
            "linux" in label || "ubuntu" in label || "debian" in label -> TerminalHostPlatform.LINUX
            else -> TerminalHostPlatform.UNKNOWN
        }
    }
}

/** One button of the key bar. */
sealed interface TerminalBarAction {
    data class Send(val key: TerminalQuickKey) : TerminalBarAction
    data class Modify(val modifier: TerminalModifier, val label: String) : TerminalBarAction
    data object Paste : TerminalBarAction
    data object Clear : TerminalBarAction
    data object Compose : TerminalBarAction
}

/**
 * Key order of RN `buildTerminalToolbarActions` (TerminalOverlayControls.tsx:43-101). Ctrl+C is Android's own key and
 * keeps its place after tab.
 */
fun terminalKeyBarActions(platform: TerminalHostPlatform): List<TerminalBarAction> = buildList {
    fun send(vararg keys: TerminalQuickKey) = keys.forEach { add(TerminalBarAction.Send(it)) }
    send(TerminalQuickKey.ARROW_UP, TerminalQuickKey.ARROW_DOWN, TerminalQuickKey.ARROW_LEFT, TerminalQuickKey.ARROW_RIGHT, TerminalQuickKey.ESCAPE)
    if (platform == TerminalHostPlatform.MAC) {
        add(TerminalBarAction.Modify(TerminalModifier.META, "CMD"))
        add(TerminalBarAction.Modify(TerminalModifier.CTRL, "CTRL"))
    } else {
        add(TerminalBarAction.Modify(TerminalModifier.CTRL, "CTRL"))
        add(TerminalBarAction.Modify(TerminalModifier.META, "ALT"))
    }
    send(TerminalQuickKey.TAB, TerminalQuickKey.CTRL_C)
    add(TerminalBarAction.Paste)
    add(TerminalBarAction.Clear)
    send(
        TerminalQuickKey.TILDE, TerminalQuickKey.PIPE, TerminalQuickKey.SLASH, TerminalQuickKey.DASH,
        TerminalQuickKey.HOME, TerminalQuickKey.END, TerminalQuickKey.PAGE_UP, TerminalQuickKey.PAGE_DOWN,
        TerminalQuickKey.SHIFT_TAB, TerminalQuickKey.SHIFT_LEFT,
    )
    add(TerminalBarAction.Compose)
}

/**
 * Turns edits of the hidden input field into the exact keys the PTY needs, so typing reaches the shell at once
 * (RN ThreadTerminalRouteScreen.tsx:564 `handleInput`).
 *
 * - Text the keyboard is still composing is sent right away and corrected with DEL if the keyboard replaces it.
 * - Hangul, Kana and Han are held until the keyboard commits them: a half-built syllable is not input yet.
 * - Invisible anchor characters sit in front of the text, so Backspace on an empty line still edits the field.
 */
class TerminalLiveInput {
    var field by mutableStateOf(EMPTY_FIELD)
        private set

    /** Composed text the shell has not received yet. The screen draws it at the cursor. */
    var pending by mutableStateOf("")
        private set

    private var sent = ""

    val isEmpty: Boolean get() = sent.isEmpty() && pending.isEmpty()

    /** Applies an edit and returns the keys to send ("" when there is nothing to send). */
    fun onFieldChange(next: TextFieldValue): String {
        val anchors = next.text.takeWhile { it == ANCHOR_CHAR }.length.coerceAtMost(ANCHOR.length)
        val body = next.text.substring(anchors)
        val stableEnd = stableLength(next, anchors, body)
        val stable = body.substring(0, stableEnd)
        val common = commonPrefixLength(sent, stable)
        val deletes = sent.codePointCount(common, sent.length) + (ANCHOR.length - anchors)
        val keys = DEL.repeat(deletes) + stable.substring(common).replace('\n', '\r')

        sent = stable
        pending = body.substring(stableEnd)
        val end = TextRange(next.text.length)
        field = when {
            anchors < ANCHOR.length -> TextFieldValue(ANCHOR + body, TextRange(ANCHOR.length + body.length))
            next.composition != null -> next
            body.length > MAX_CONTEXT_CHARS -> EMPTY_FIELD.also { sent = "" }
            next.selection != end -> next.copy(selection = end)
            else -> next
        }
        return keys
    }

    /** Returns composed text that was not sent yet and starts an empty line. */
    fun flush(): String = pending.also { reset() }

    fun reset() {
        sent = ""
        pending = ""
        field = EMPTY_FIELD
    }

    private fun stableLength(next: TextFieldValue, anchors: Int, body: String): Int {
        val composition = next.composition ?: return body.length
        if (composition.max != next.text.length) return body.length
        val start = (composition.min - anchors).coerceIn(0, body.length)
        return if (body.substring(start).codePoints().anyMatch(::isComposedScript)) start else body.length
    }

    private fun commonPrefixLength(a: String, b: String): Int {
        val limit = minOf(a.length, b.length)
        var i = 0
        while (i < limit && a[i] == b[i]) i += 1
        // Never cut a surrogate pair in half.
        return if (i > 0 && a[i - 1].isHighSurrogate()) i - 1 else i
    }

    private fun isComposedScript(codePoint: Int): Boolean = when (UnicodeScript.of(codePoint)) {
        UnicodeScript.HANGUL, UnicodeScript.HIRAGANA, UnicodeScript.KATAKANA, UnicodeScript.HAN, UnicodeScript.BOPOMOFO -> true
        else -> false
    }

    companion object {
        const val DEL: String = "\u007F"
        private const val ANCHOR_CHAR = '\u200B'
        internal const val ANCHOR: String = "\u200B\u200B\u200B\u200B"
        private const val MAX_CONTEXT_CHARS = 256
        private val EMPTY_FIELD = TextFieldValue(ANCHOR, TextRange(ANCHOR.length))
    }
}

/** Keys of a hardware keyboard that a text field would swallow or use for its own cursor. Null leaves the key alone. */
internal fun terminalHardwareKeySequence(key: Key, shift: Boolean, ctrl: Boolean, alt: Boolean): String? {
    if (ctrl && !alt) {
        val letter = (key.nativeKeyCodeLetter() ?: return null)
        return TerminalControlSequence.encodeCtrl(letter)
    }
    if (ctrl || alt) return null
    return when (key) {
        Key.Enter, Key.NumPadEnter -> "\r"
        Key.Tab -> if (shift) TerminalQuickKey.SHIFT_TAB.sequence else TerminalQuickKey.TAB.sequence
        Key.Escape -> TerminalQuickKey.ESCAPE.sequence
        Key.DirectionUp -> TerminalQuickKey.ARROW_UP.sequence
        Key.DirectionDown -> TerminalQuickKey.ARROW_DOWN.sequence
        Key.DirectionLeft -> if (shift) TerminalQuickKey.SHIFT_LEFT.sequence else TerminalQuickKey.ARROW_LEFT.sequence
        Key.DirectionRight -> TerminalQuickKey.ARROW_RIGHT.sequence
        Key.MoveHome -> TerminalQuickKey.HOME.sequence
        Key.MoveEnd -> TerminalQuickKey.END.sequence
        Key.PageUp -> TerminalQuickKey.PAGE_UP.sequence
        Key.PageDown -> TerminalQuickKey.PAGE_DOWN.sequence
        else -> null
    }
}

private fun Key.nativeKeyCodeLetter(): Char? {
    val code = (keyCode shr 32).toInt()
    return if (code in android.view.KeyEvent.KEYCODE_A..android.view.KeyEvent.KEYCODE_Z) 'a' + (code - android.view.KeyEvent.KEYCODE_A) else null
}

/** The invisible field that receives the keyboard while keys go straight to the shell. */
@Composable
internal fun TerminalLiveInputField(
    input: TerminalLiveInput,
    enabled: Boolean,
    keyboardOptions: KeyboardOptions,
    onKeys: (String) -> Unit,
    onPasteShortcut: () -> Unit,
    modifier: Modifier = Modifier,
) {
    fun sendAfterPending(keys: String) {
        onKeys(input.flush() + keys)
    }
    BasicTextField(
        value = input.field,
        onValueChange = { next -> input.onFieldChange(next).takeIf { it.isNotEmpty() }?.let(onKeys) },
        enabled = enabled,
        singleLine = true,
        textStyle = GoatTokens.MonoStyle.copy(color = Color.Transparent),
        cursorBrush = SolidColor(Color.Transparent),
        keyboardOptions = keyboardOptions,
        keyboardActions = KeyboardActions(onSend = { sendAfterPending("\r") }),
        modifier = modifier
            .fillMaxWidth()
            .heightIn(max = 1.dp)
            .alpha(0f)
            .onPreviewKeyEvent { event ->
                if (event.type != KeyEventType.KeyDown || event.isMetaPressed) return@onPreviewKeyEvent false
                if (event.isCtrlPressed && event.key == Key.V) {
                    onPasteShortcut()
                    return@onPreviewKeyEvent true
                }
                if (event.key == Key.Backspace && input.isEmpty) {
                    onKeys(TerminalLiveInput.DEL)
                    return@onPreviewKeyEvent true
                }
                val keys = terminalHardwareKeySequence(event.key, event.isShiftPressed, event.isCtrlPressed, event.isAltPressed)
                    ?: return@onPreviewKeyEvent false
                sendAfterPending(keys)
                true
            }
            .semantics { contentDescription = "Terminal keyboard input" },
    )
}

/** RN keyboard accessory toolbar (`ThreadTerminal--default-keyboard-up.png`) with a pinned keyboard-dismiss button. */
@Composable
fun TerminalQuickKeysRow(
    enabled: Boolean,
    platform: TerminalHostPlatform,
    activeModifier: TerminalModifier?,
    onToggleModifier: (TerminalModifier) -> Unit,
    onSendKey: (TerminalQuickKey) -> Unit,
    onPaste: () -> Unit,
    onClear: () -> Unit,
    onOpenCompose: () -> Unit,
    onDismissKeyboard: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxWidth()) {
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
        Row(
            modifier = Modifier.fillMaxWidth().background(colors.screen).padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                for (action in terminalKeyBarActions(platform)) {
                    when (action) {
                        is TerminalBarAction.Send -> TerminalAccessoryKeyButton(
                            label = action.key.label,
                            contentDescription = action.key.contentDescription,
                            enabled = enabled,
                            isCircle = action.key.label.length == 1,
                            onClick = { onSendKey(action.key) },
                        )
                        is TerminalBarAction.Modify -> TerminalAccessoryKeyButton(
                            label = action.label,
                            contentDescription = when {
                                action.modifier == TerminalModifier.CTRL -> "Control modifier"
                                platform == TerminalHostPlatform.MAC -> "Command modifier"
                                else -> "Alt modifier"
                            },
                            enabled = enabled,
                            active = activeModifier == action.modifier,
                            stateText = if (activeModifier == action.modifier) "Active" else "Inactive",
                            onClick = { onToggleModifier(action.modifier) },
                        )
                        TerminalBarAction.Paste -> TerminalAccessoryKeyButton("Paste", "Paste clipboard into terminal", enabled, onClick = onPaste)
                        TerminalBarAction.Clear -> TerminalAccessoryKeyButton("Clear", "Clear terminal scrollback", enabled, onClick = onClear)
                        TerminalBarAction.Compose -> TerminalAccessoryKeyButton("Compose", "Compose multi-line terminal paste", enabled, onClick = onOpenCompose)
                    }
                }
            }
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onDismissKeyboard)
                    .semantics { contentDescription = "Dismiss keyboard" },
                contentAlignment = Alignment.Center,
            ) {
                Surface(
                    shape = CircleShape,
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.size(42.dp),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(Icons.Rounded.Keyboard, contentDescription = null, tint = colors.icon, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
    }
}

@Composable
private fun TerminalAccessoryKeyButton(
    label: String,
    contentDescription: String,
    enabled: Boolean,
    active: Boolean = false,
    isCircle: Boolean = false,
    stateText: String? = null,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val container = if (active) colors.primary else colors.card
    val ink = when { !enabled -> colors.foregroundTertiary; active -> colors.onPrimary; else -> colors.foreground }
    Box(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = if (isCircle) GoatTokens.MinTouchTarget else 56.dp)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { this.contentDescription = contentDescription; if (stateText != null) this.stateDescription = stateText },
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = CircleShape,
            color = container,
            border = if (active) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = if (isCircle) Modifier.size(42.dp) else Modifier.heightIn(min = 42.dp).widthIn(min = 56.dp),
        ) {
            Box(modifier = if (isCircle) Modifier else Modifier.padding(horizontal = 14.dp), contentAlignment = Alignment.Center) {
                Text(label, style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Medium), color = ink, maxLines = 1)
            }
        }
    }
}

/** RN fit pill (TerminalOverlayControls.tsx:157-201): another viewer sized the shared terminal differently. */
@Composable
internal fun TerminalFitPill(grid: TerminalDimensions, label: String, onFit: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onFit,
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics { contentDescription = label; stateDescription = "${grid.cols} by ${grid.rows}" },
    ) {
        Box(modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
            Text(label, style = GoatTokens.TabularNumericStyle, color = colors.foreground, maxLines = 1)
        }
    }
}

/** Terminal text size, as RN keeps it (terminalPreferences.ts, appearancePreferences.ts:244). */
object TerminalFontSize {
    const val DEFAULT_PT: Double = 10.5
    const val MIN_PT: Double = 6.0
    const val MAX_PT: Double = 14.0
    const val STEP_PT: Double = 0.5

    fun effective(custom: Boolean, storedPt: Double): Double = if (custom) storedPt.coerceIn(MIN_PT, MAX_PT) else DEFAULT_PT
    fun step(currentPt: Double, direction: Int): Double = (currentPt + STEP_PT * direction).coerceIn(MIN_PT, MAX_PT)
}

/** The person's terminal text size: the Appearance setting, changed from here with A- and A+. */
internal class TerminalFontSizeController(
    private val settings: SettingsSuiteService,
    private val scope: CoroutineScope,
    private val readsSnapshot: Boolean,
    private val readStored: () -> SettingsAppearancePrefs?,
) {
    var sizePt by mutableStateOf(TerminalFontSize.DEFAULT_PT)
        private set
    private var saveJob: Job? = null

    /** Loading a live settings snapshot asks the computer for much more, so there only the phone's own store is read. */
    suspend fun load() {
        val prefs = readStored() ?: if (readsSnapshot) (settings.loadSnapshot() as? M4CResult.Success)?.value?.appearance else null
        if (prefs != null) sizePt = TerminalFontSize.effective(prefs.terminalCustomFont, prefs.terminalFontPt)
    }

    fun refreshStored() {
        readStored()?.let { sizePt = TerminalFontSize.effective(it.terminalCustomFont, it.terminalFontPt) }
    }

    fun step(direction: Int) {
        val next = TerminalFontSize.step(sizePt, direction)
        if (next == sizePt) return
        sizePt = next
        saveJob?.cancel()
        saveJob = scope.launch {
            // Both are stored before the service refreshes its page, so leaving the screen cannot lose one of them.
            launch(start = CoroutineStart.UNDISPATCHED) { settings.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, true)) }
            launch(start = CoroutineStart.UNDISPATCHED) { settings.apply(SettingsMutation.Step(SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF, (next * 2).roundToInt())) }
        }
    }
}

/** The stored text size. Settings writes half points; the whole-point value is the older form. */
internal fun readStoredTerminalFont(context: Context): SettingsAppearancePrefs? {
    val (toggles, _, steps) = SettingsLocalPrefsStore { context }.snapshot()
    val custom = toggles[SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM]
    val pt = steps[SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF]?.div(2.0) ?: steps[SettingsControlIds.APPEARANCE_TERMINAL_SIZE]?.toDouble()
    if (custom == null && pt == null) return null
    return SettingsAppearancePrefs(terminalCustomFont = custom ?: false, terminalFontPt = pt ?: TerminalFontSize.DEFAULT_PT)
}

@Composable
internal fun rememberTerminalFontSize(coreClient: GoatCoreClient): TerminalFontSizeController {
    val context = LocalContext.current.applicationContext
    val scope = rememberCoroutineScope()
    val controller = remember(coreClient, context) {
        TerminalFontSizeController(coreClient.settingsSuite, scope, coreClient !is LiveTerminalStreamClient) { readStoredTerminalFont(context) }
    }
    LaunchedEffect(controller) { controller.load() }
    DisposableEffect(controller) {
        val prefs = context.getSharedPreferences(SettingsLocalPrefsStore.PREFS_NAME, Context.MODE_PRIVATE)
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> controller.refreshStored() }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        onDispose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }
    return controller
}

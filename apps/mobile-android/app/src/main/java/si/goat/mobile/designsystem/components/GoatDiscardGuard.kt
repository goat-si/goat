package si.goat.mobile.designsystem.components

import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.activity.findViewTreeOnBackPressedDispatcherOwner
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalView
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.SheetState
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.navigation.KeepUnsavedForm
import si.goat.mobile.navigation.UnsavedForm

/**
 * Asks before a form closes with words the person typed. Every way out goes through it: the close button and Back call
 * [close], and a sheet that can be dragged or tapped away asks [holds]. A form that saved closes without it. One that is
 * busy saving or sending also keeps a link waiting, and stays whatever the answer is.
 */
@Stable
internal class GoatDiscardGuard(
    private val isDirty: () -> Boolean,
    private val isBusy: () -> Boolean = { false },
    private val onClose: () -> Unit,
) : UnsavedForm {
    var isAsking by mutableStateOf(false)
        private set

    private var afterDiscard: (() -> Unit)? = null

    /** The form is still on screen with its words when the link that waited opens. */
    private var isDiscarding = false

    override fun holds(then: () -> Unit): Boolean {
        if (isDiscarding || !(isBusy() || isDirty())) return false
        isAsking = true
        afterDiscard = then
        return true
    }

    /** Closes a form with nothing to lose, and asks about any other. Does nothing while the form is busy. */
    fun close() {
        if (!isBusy() && !holds()) onClose()
    }

    /** True when the form has to stay because the person is asked first. */
    fun holds(): Boolean = isDirty().also {
        afterDiscard = null
        if (it) isAsking = true
    }

    fun keepEditing() {
        isAsking = false
        afterDiscard = null
    }

    fun discard() {
        val next = afterDiscard
        keepEditing()
        if (isBusy()) return
        isDiscarding = true
        onClose()
        next?.invoke()
        isDiscarding = false
    }
}

/** Show a [GoatDiscardDialog] for it next to the form. A page whose form is not always there says when it [isOpen]. */
@Composable
internal fun rememberDiscardGuard(isDirty: Boolean, isBusy: Boolean = false, isOpen: Boolean = true, onClose: () -> Unit): GoatDiscardGuard {
    val dirty by rememberUpdatedState(isDirty)
    val busy by rememberUpdatedState(isBusy)
    val close by rememberUpdatedState(onClose)
    val guard = remember { GoatDiscardGuard({ dirty }, { busy }, { close() }) }
    if (isOpen) {
        KeepUnsavedForm(guard)
        // The question goes with the form it is about.
        DisposableEffect(guard) { onDispose(guard::keepEditing) }
    }
    return guard
}

@Composable
internal fun GoatDiscardDialog(guard: GoatDiscardGuard) {
    if (!guard.isAsking) return
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = guard::keepEditing,
        containerColor = colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        title = { Text(stringResource(R.string.b33_l6_discard_title), style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
        text = { Text(stringResource(R.string.b33_l6_discard_message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
        confirmButton = {
            TextButton(onClick = guard::discard) {
                Text(stringResource(R.string.b33_l6_discard), style = MaterialTheme.typography.labelLarge, color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(onClick = guard::keepEditing) {
                Text(stringResource(R.string.b33_l6_discard_keep), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            }
        },
    )
}

/**
 * A sheet with a form in it. It stays while it is busy, and whichever way the person leaves it (its buttons through [close], Back, a
 * swipe or a tap outside), typed words are asked about first. The sheet takes [state] and [properties] and has a [GoatFormSheetBack].
 */
@OptIn(ExperimentalMaterial3Api::class)
@Stable
internal class GoatFormSheet(val state: SheetState, val close: () -> Unit, val leave: () -> Unit) {
    /** Material hides a sheet on Back without asking, so [GoatFormSheetBack] answers Back. */
    val properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun rememberGoatFormSheet(isDirty: Boolean, isBusy: Boolean = false, skipPartiallyExpanded: Boolean = true, onClose: () -> Unit): GoatFormSheet {
    val guard = rememberDiscardGuard(isDirty = isDirty, isBusy = isBusy, onClose = onClose)
    // The sheet keeps the first of these it is given, so it reads what is true when it is asked.
    val mayHide by rememberUpdatedState({ !isBusy && !guard.holds() })
    val closeNow by rememberUpdatedState(onClose)
    val state = rememberModalBottomSheetState(
        skipPartiallyExpanded = skipPartiallyExpanded,
        confirmValueChange = remember { { target: SheetValue -> target != SheetValue.Hidden || mayHide() } },
    )
    val scope = rememberCoroutineScope()
    GoatDiscardDialog(guard)
    return remember(state, scope) {
        GoatFormSheet(
            state = state,
            close = { if (mayHide()) closeNow() },
            leave = { if (mayHide()) scope.launch { state.hide() }.invokeOnCompletion { closeNow() } },
        )
    }
}

/** Back for [form], placed in the content of its sheet. */
@Composable
internal fun GoatFormSheetBack(form: GoatFormSheet) = GoatSheetBack { BackHandler(onBack = form.leave) }

/**
 * Lets every BackHandler in [content] hear system Back while a sheet is open.
 *
 * A sheet is a window of its own, and the system gives Back to that window. The page below hands its own Back down to
 * all it shows (GoatBackRouter), so without this a BackHandler in the sheet waits for a Back that never reaches the page.
 */
@Composable
internal fun GoatSheetBack(content: @Composable () -> Unit) {
    val sheetBack = LocalView.current.findViewTreeOnBackPressedDispatcherOwner() ?: LocalOnBackPressedDispatcherOwner.current
    if (sheetBack == null) content() else CompositionLocalProvider(LocalOnBackPressedDispatcherOwner provides sheetBack, content)
}

package si.goat.mobile.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.staticCompositionLocalOf

/** A form that may hold words the person typed. */
internal interface UnsavedForm {
    /** True when the form stays and asks first. [then] runs once the words are discarded, and never when the person keeps editing. */
    fun holds(then: () -> Unit): Boolean
}

/** Whose links ask the forms below. Null where no link opens, as in a preview. */
internal val LocalUnsavedForms = staticCompositionLocalOf<GoatNavigator?> { null }

/** A link asks [form] before it takes the page away. */
@Composable
internal fun KeepUnsavedForm(form: UnsavedForm) {
    val navigator = LocalUnsavedForms.current ?: return
    DisposableEffect(navigator, form) {
        navigator.unsavedForms += form
        onDispose { navigator.unsavedForms -= form }
    }
}

/** True when a form with unsaved words asks first. The one on top is asked, and the next one when [open] runs again. */
internal fun GoatNavigator.asksUnsavedForm(open: () -> Unit): Boolean = unsavedForms.toList().asReversed().any { it.holds(open) }

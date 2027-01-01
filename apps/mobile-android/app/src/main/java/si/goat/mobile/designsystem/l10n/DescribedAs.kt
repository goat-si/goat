package si.goat.mobile.designsystem.l10n

import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription

/** What TalkBack says. A semantics block cannot read a string resource, an argument can. */
internal fun Modifier.describedAs(label: String? = null, state: String? = null): Modifier = semantics {
    label?.let { contentDescription = it }
    state?.let { stateDescription = it }
}

package si.goat.mobile.features.liveview.overlay

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource

/**
 * User-visible text a Wave 11F model or view model produces. UI copy is always a string resource (translated from
 * RN's catalogs, N5-209); [Raw] carries text that arrives from the host, such as an error message, and is shown as is.
 */
sealed interface Wave11FText {
    data class Res(@StringRes val id: Int, val args: List<Any> = emptyList()) : Wave11FText {
        constructor(@StringRes id: Int, vararg args: Any) : this(id, args.toList())
    }

    data class Raw(val text: String) : Wave11FText
}

@Composable
fun Wave11FText.resolve(): String = when (this) {
    is Wave11FText.Res -> stringResource(id, *args.toTypedArray())
    is Wave11FText.Raw -> text
}

fun Wave11FText.resolve(resources: Resources): String = when (this) {
    is Wave11FText.Res -> resources.getString(id, *args.toTypedArray())
    is Wave11FText.Raw -> text
}

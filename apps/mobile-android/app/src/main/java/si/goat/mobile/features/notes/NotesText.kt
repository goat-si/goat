package si.goat.mobile.features.notes

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource

/**
 * User-visible text produced by Notes models and outbox controllers (pass-7 N8-307).
 * UI copy resolves from Android string resources (`strings_a8_notes.xml`); [Raw] carries
 * host-supplied values such as folder names, thread titles, or server error messages.
 */
sealed interface NotesText {
    data class Res(@StringRes val id: Int, val args: List<Any> = emptyList()) : NotesText {
        constructor(@StringRes id: Int, vararg args: Any) : this(id, args.toList())
    }

    data class Raw(val text: String) : NotesText

    data class Joined(val separator: String, val parts: List<NotesText>) : NotesText
}

@Composable
fun NotesText.resolve(): String = when (this) {
    is NotesText.Res -> {
        if (args.isEmpty()) {
            stringResource(id)
        } else {
            val resolvedArgs = arrayOfNulls<Any>(args.size)
            for (i in args.indices) {
                resolvedArgs[i] = when (val arg = args[i]) {
                    is NotesText -> arg.resolve()
                    else -> arg
                }
            }
            @Suppress("UNCHECKED_CAST")
            stringResource(id, *(resolvedArgs as Array<Any>))
        }
    }
    is NotesText.Raw -> text
    is NotesText.Joined -> {
        val sb = StringBuilder()
        for (i in parts.indices) {
            if (i > 0) sb.append(separator)
            sb.append(parts[i].resolve())
        }
        sb.toString()
    }
}

fun NotesText.resolve(resources: Resources): String = when (this) {
    is NotesText.Res -> {
        if (args.isEmpty()) {
            resources.getString(id)
        } else {
            val resolvedArgs = Array<Any>(args.size) { i ->
                when (val arg = args[i]) {
                    is NotesText -> arg.resolve(resources)
                    else -> arg
                }
            }
            resources.getString(id, *resolvedArgs)
        }
    }
    is NotesText.Raw -> text
    is NotesText.Joined -> parts.joinToString(separator) { it.resolve(resources) }
}

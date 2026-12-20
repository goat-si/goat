package si.goat.mobile.features.threads.attach

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource

/**
 * User-visible text produced by composer and question attachment logic (pass-7 N8-307).
 * UI copy resolves from Android string resources (`strings_a8_composer.xml`); [Raw] carries
 * host- or runtime-returned error messages.
 */
sealed interface ComposerAttachText {
    data class Res(@StringRes val id: Int, val args: List<Any> = emptyList()) : ComposerAttachText {
        constructor(@StringRes id: Int, vararg args: Any) : this(id, args.toList())
    }

    data class Raw(val text: String) : ComposerAttachText

    data class Joined(val separator: String, val parts: List<ComposerAttachText>) : ComposerAttachText
}

@Composable
fun ComposerAttachText.resolve(): String = when (this) {
    is ComposerAttachText.Res -> {
        if (args.isEmpty()) {
            stringResource(id)
        } else {
            val resolvedArgs = arrayOfNulls<Any>(args.size)
            for (i in args.indices) {
                resolvedArgs[i] = when (val arg = args[i]) {
                    is ComposerAttachText -> arg.resolve()
                    else -> arg
                }
            }
            @Suppress("UNCHECKED_CAST")
            stringResource(id, *(resolvedArgs as Array<Any>))
        }
    }
    is ComposerAttachText.Raw -> text
    is ComposerAttachText.Joined -> {
        val sb = StringBuilder()
        for (i in parts.indices) {
            if (i > 0) sb.append(separator)
            sb.append(parts[i].resolve())
        }
        sb.toString()
    }
}

fun ComposerAttachText.resolve(resources: Resources): String = when (this) {
    is ComposerAttachText.Res -> {
        if (args.isEmpty()) {
            resources.getString(id)
        } else {
            val resolvedArgs = Array<Any>(args.size) { i ->
                when (val arg = args[i]) {
                    is ComposerAttachText -> arg.resolve(resources)
                    else -> arg
                }
            }
            resources.getString(id, *resolvedArgs)
        }
    }
    is ComposerAttachText.Raw -> text
    is ComposerAttachText.Joined -> parts.joinToString(separator) { it.resolve(resources) }
}

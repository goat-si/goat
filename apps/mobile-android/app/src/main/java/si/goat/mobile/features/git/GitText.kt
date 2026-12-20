package si.goat.mobile.features.git

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource

/**
 * User-visible text produced by Git logic and state controllers (pass-7 N8-307).
 * UI copy always resolves from Android string resources (`strings_a8_git.xml`); [Raw] carries
 * host-returned text such as branch names or server error messages.
 */
sealed interface GitText {
    data class Res(@StringRes val id: Int, val args: List<Any> = emptyList()) : GitText {
        constructor(@StringRes id: Int, vararg args: Any) : this(id, args.toList())
    }

    data class Raw(val text: String) : GitText

    data class Joined(val separator: String, val parts: List<GitText>) : GitText
}

@Composable
fun GitText.resolve(): String = when (this) {
    is GitText.Res -> {
        if (args.isEmpty()) {
            stringResource(id)
        } else {
            val resolvedArgs = arrayOfNulls<Any>(args.size)
            for (i in args.indices) {
                resolvedArgs[i] = when (val arg = args[i]) {
                    is GitText -> arg.resolve()
                    else -> arg
                }
            }
            @Suppress("UNCHECKED_CAST")
            stringResource(id, *(resolvedArgs as Array<Any>))
        }
    }
    is GitText.Raw -> text
    is GitText.Joined -> {
        val sb = StringBuilder()
        for (i in parts.indices) {
            if (i > 0) sb.append(separator)
            sb.append(parts[i].resolve())
        }
        sb.toString()
    }
}

fun GitText.resolve(resources: Resources): String = when (this) {
    is GitText.Res -> {
        if (args.isEmpty()) {
            resources.getString(id)
        } else {
            val resolvedArgs = Array<Any>(args.size) { i ->
                when (val arg = args[i]) {
                    is GitText -> arg.resolve(resources)
                    else -> arg
                }
            }
            resources.getString(id, *resolvedArgs)
        }
    }
    is GitText.Raw -> text
    is GitText.Joined -> parts.joinToString(separator) { it.resolve(resources) }
}

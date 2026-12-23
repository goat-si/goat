package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import si.goat.mobile.features.richcontent.rememberMessageLinkHandler

/** Opens a thread named in text that has no feed around it, such as a subagent's recorded work. */
@Composable
internal fun rememberThreadLinkOpener(): (String) -> Unit {
    val links = rememberMessageLinkHandler()
    return remember(links) { { threadId -> links.openUri("goat-thread://v1/$threadId") } }
}

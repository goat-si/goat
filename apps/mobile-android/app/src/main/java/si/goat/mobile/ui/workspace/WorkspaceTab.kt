package si.goat.mobile.ui.workspace

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import si.goat.mobile.R

/**
 * The 4 fixed root tabs of GOAT 2 Native Android.
 */
enum class WorkspaceTab(
    val route: String,
    @StringRes val labelRes: Int,
    @DrawableRes val iconRes: Int,
) {
    BOTS(
        route = "bots",
        labelRes = R.string.tab_bots,
        iconRes = R.drawable.ic_goat_bots,
    ),
    THREADS(
        route = "threads",
        labelRes = R.string.tab_threads,
        iconRes = R.drawable.ic_goat_threads,
    ),
    INBOX(
        route = "inbox",
        labelRes = R.string.tab_inbox,
        iconRes = R.drawable.ic_goat_inbox,
    ),
    LIBRARY(
        route = "library",
        labelRes = R.string.tab_library,
        iconRes = R.drawable.ic_goat_library,
    ),
    ;

    fun showsAttentionBadge(needsYouCount: Int): Boolean =
        this == INBOX && needsYouCount > 0

    companion object {
        val FIXED_ORDER: List<WorkspaceTab> = listOf(BOTS, THREADS, INBOX, LIBRARY)
    }
}

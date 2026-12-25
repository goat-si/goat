package si.goat.mobile.testsupport

import android.view.View
import android.view.ViewGroup
import androidx.compose.ui.platform.ViewRootForTest

internal fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
    is ViewRootForTest -> listOf(view)
    is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
    else -> emptyList()
}

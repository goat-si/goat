package si.goat.mobile.navigation

import androidx.compose.runtime.compositionLocalOf

/** The thread shown beside the list on a tablet or an open foldable, so its row is marked. Null where the list fills the window. */
val LocalThreadBesideList = compositionLocalOf<GoatThreadRef?> { null }

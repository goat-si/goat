package si.goat.mobile.androidupdater

import androidx.core.content.FileProvider

/** Dedicated FileProvider subclass so Manifest Merger never collides with another library's FileProvider. */
open class GoatApkUpdateFileProvider : FileProvider()

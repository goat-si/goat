package expo.modules.goatandroidupdater

import androidx.core.content.FileProvider

/** Dedicated FileProvider subclass so Manifest Merger never collides with another library's FileProvider. */
class GoatApkUpdateFileProvider : FileProvider()

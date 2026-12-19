package si.goat.mobile.ui.features.library

import android.content.Context
import android.net.Uri
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Android document picker equivalent of RN features/artifacts/ArtifactsBrowser.tsx:109-120. */
internal suspend fun saveArtifactText(context: Context, uri: Uri, text: String) = withContext(Dispatchers.IO) {
    val output = context.contentResolver.openOutputStream(uri) ?: throw IOException("No output stream")
    output.use { it.write(text.toByteArray(Charsets.UTF_8)) }
}

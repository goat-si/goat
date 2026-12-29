package si.goat.mobile.designsystem.l10n

import android.content.res.Configuration
import java.util.Locale

/** The language of this configuration, or of the phone when it names none. */
internal val Configuration.firstLocale: Locale get() = locales[0] ?: Locale.getDefault()

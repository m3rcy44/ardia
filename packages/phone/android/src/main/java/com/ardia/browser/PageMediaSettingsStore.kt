package com.ardia.browser

import android.content.Context
import android.content.SharedPreferences

data class PageMediaSettings(
    val keepsPlaying: Boolean = true,
    val skipSeconds: Int = PageMediaSettingsStore.STANDARD_SKIP,
    val automaticPictureInPicture: Boolean = true,
) {
    companion object {
        fun of(keepsPlaying: Any?, skipSeconds: Any?, automaticPictureInPicture: Any?): PageMediaSettings {
            val skip = (skipSeconds as? Number)?.toDouble()?.let { PageMediaFrames.skipSeconds(it) }?.takeIf { it > 0 } ?: PageMediaSettingsStore.STANDARD_SKIP
            return PageMediaSettings(keepsPlaying as? Boolean ?: true, skip, automaticPictureInPicture as? Boolean ?: true)
        }
    }
}

class PageMediaSettingsStore(private val preferences: SharedPreferences?) {
    constructor(context: Context) : this(context.getSharedPreferences(FILE, Context.MODE_PRIVATE))

    var current: PageMediaSettings = read()
        private set

    fun apply(next: PageMediaSettings): Boolean {
        if (next == current) return false
        val keepsPlayingChanged = next.keepsPlaying != current.keepsPlaying
        current = next
        preferences?.edit()
            ?.putBoolean(KEEPS_PLAYING, next.keepsPlaying)
            ?.putInt(SKIP_SECONDS, next.skipSeconds)
            ?.putBoolean(AUTOMATIC_PICTURE_IN_PICTURE, next.automaticPictureInPicture)
            ?.apply()
        return keepsPlayingChanged
    }

    private fun read(): PageMediaSettings {
        val stored = preferences ?: return PageMediaSettings()
        return PageMediaSettings.of(
            if (stored.contains(KEEPS_PLAYING)) stored.getBoolean(KEEPS_PLAYING, true) else null,
            if (stored.contains(SKIP_SECONDS)) stored.getInt(SKIP_SECONDS, STANDARD_SKIP) else null,
            if (stored.contains(AUTOMATIC_PICTURE_IN_PICTURE)) stored.getBoolean(AUTOMATIC_PICTURE_IN_PICTURE, true) else null,
        )
    }

    companion object {
        const val STANDARD_SKIP = 15
        const val FILE = "ardia-page-media"
        private const val KEEPS_PLAYING = "keepsPlaying"
        private const val SKIP_SECONDS = "skipSeconds"
        private const val AUTOMATIC_PICTURE_IN_PICTURE = "automaticPictureInPicture"
    }
}

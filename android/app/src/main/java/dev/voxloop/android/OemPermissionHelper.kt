package dev.voxloop.android

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import java.util.Locale

/**
 * Pure OEM helpers for vendor-specific background-launch permission screens
 * (such as Xiaomi / Redmi / POCO HyperOS & MIUI "Display pop-up windows while running in the background").
 */
object OemPermissionHelper {

    const val ACTION_MIUI_APP_PERM_EDITOR = "miui.intent.action.APP_PERM_EDITOR"
    const val EXTRA_MIUI_PKGNAME = "extra_pkgname"
    const val XIAOMI_BG_POPUP_HINT =
        "On Xiaomi/POCO: enable 'Display pop-up windows while running in the background'."

    private val XIAOMI_MARKERS = arrayOf("xiaomi", "redmi", "poco")

    fun isXiaomiFamily(manufacturer: String?, brand: String?): Boolean {
        val m = manufacturer?.trim()?.lowercase(Locale.ROOT).orEmpty()
        val b = brand?.trim()?.lowercase(Locale.ROOT).orEmpty()
        return XIAOMI_MARKERS.any { marker -> m.contains(marker) || b.contains(marker) }
    }

    fun buildXiaomiAppPermEditorIntent(packageName: String): Intent {
        return Intent(ACTION_MIUI_APP_PERM_EDITOR).apply {
            putExtra(EXTRA_MIUI_PKGNAME, packageName)
        }
    }

    fun buildAppDetailsFallbackIntent(packageName: String): Intent {
        return Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.parse("package:$packageName"),
        )
    }
}

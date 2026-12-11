package com.linkjet.app.share

import android.content.Context
import android.content.Intent
import androidx.core.app.Person
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import com.linkjet.app.R
import com.linkjet.app.ShareActivity

object DirectShareManager {

    private const val SHORTCUT_ID = "linkjet_paired_laptop"
    private const val CATEGORY_DIRECT_SHARE = "com.linkjet.app.category.DIRECT_SHARE"

    fun publishPairedLaptop(context: Context, laptopName: String) {
        val intent = Intent(context, ShareActivity::class.java).apply {
            action = Intent.ACTION_SEND
        }
        val shortcut = ShortcutInfoCompat.Builder(context, SHORTCUT_ID)
            .setShortLabel(laptopName)
            .setLongLabel("Send via LinkJet to $laptopName")
            .setIcon(IconCompat.createWithResource(context, R.drawable.ic_launcher))
            .setIntent(intent)
            .setCategories(setOf(CATEGORY_DIRECT_SHARE))
            .setLongLived(true)
            .setPerson(Person.Builder().setName(laptopName).build())
            .build()

        ShortcutManagerCompat.pushDynamicShortcut(context, shortcut)
    }

    fun clearShortcuts(context: Context) {
        ShortcutManagerCompat.removeDynamicShortcuts(context, listOf(SHORTCUT_ID))
    }
}

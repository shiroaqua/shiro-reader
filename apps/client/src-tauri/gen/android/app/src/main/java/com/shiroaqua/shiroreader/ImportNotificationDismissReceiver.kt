package com.shiroaqua.shiroreader

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

class ImportNotificationDismissReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val generation = intent.getLongExtra(ImportNotificationCoordinator.EXTRA_GENERATION, -1L)
    ImportNotificationCoordinator.onNotificationDismissed(context.applicationContext, generation)
  }
}

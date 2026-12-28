package com.chatsystems.push

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import java.security.SecureRandom
import org.json.JSONObject

class PushService : FirebaseMessagingService() {
    override fun onMessageReceived(message: RemoteMessage) {
        val (key, push) = PushCrypto.read(PushKeys(this), message.data) ?: return
        val opened = JSONObject()
            .put("server", key.server)
            .put("path", push.optString("path", "/app"))
        val huddle = push.optJSONObject("huddle")
        if (message.data["t"] == "ring" && huddle != null) {
            Calls.ring(this, opened.put("huddle", huddle).toString(), push.optString("title"), push.optString("body"))
            return
        }
        show(this, push, opened.toString())
    }

    override fun onRegistered(fid: String) {
        Registration.arrived(this, fid)
    }

    companion object {
        private const val CHANNEL = "messages"

        fun icon(context: Context): Int =
            context.resources.getIdentifier("ic_notification", "drawable", context.packageName)
                .takeIf { it != 0 } ?: context.applicationInfo.icon

        fun opening(context: Context, opened: String, request: Int): PendingIntent {
            val launch = context.packageManager.getLaunchIntentForPackage(context.packageName)!!.apply {
                putExtra(PushPlugin.EXTRA_OPENED, opened)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            }
            return PendingIntent.getActivity(
                context, request, launch, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            )
        }

        fun show(context: Context, push: JSONObject, opened: String) {
            val manager = context.getSystemService(NotificationManager::class.java)
            if (manager.getNotificationChannel(CHANNEL) == null) {
                manager.createNotificationChannel(
                    NotificationChannel(CHANNEL, "Messages", NotificationManager.IMPORTANCE_HIGH)
                )
            }
            val id = SecureRandom().nextInt(Int.MAX_VALUE)
            val notification = NotificationCompat.Builder(context, CHANNEL)
                .setSmallIcon(icon(context))
                .setContentTitle(push.optString("title"))
                .setContentText(push.optString("body"))
                .setStyle(NotificationCompat.BigTextStyle().bigText(push.optString("body")))
                .setNumber(push.optInt("badge", 0))
                .setAutoCancel(true)
                .setCategory(NotificationCompat.CATEGORY_MESSAGE)
                .setContentIntent(opening(context, opened, id))
                .build()
            manager.notify(push.optString("group").ifEmpty { null }, id, notification)
        }
    }
}

package com.chatsystems.push

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.RingtoneManager
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.telecom.Connection
import android.telecom.ConnectionRequest
import android.telecom.ConnectionService
import android.telecom.DisconnectCause
import android.telecom.PhoneAccount
import android.telecom.PhoneAccountHandle
import android.telecom.TelecomManager
import androidx.core.app.NotificationCompat
import androidx.core.app.Person

object Calls {
    private const val CHANNEL = "huddle_ring"
    private const val NOTIFICATION = 7301
    private const val RING_MILLIS = 45_000L
    private const val EXTRA_OPENED = "opened"
    private const val EXTRA_TITLE = "title"
    private const val EXTRA_TEXT = "text"
    var current: HuddleConnection? = null

    private fun handle(context: Context) =
        PhoneAccountHandle(ComponentName(context, HuddleConnectionService::class.java), "huddles")

    fun ring(context: Context, opened: String, title: String, text: String) {
        current?.finish(DisconnectCause.OTHER)
        try {
            val telecom = context.getSystemService(TelecomManager::class.java)
            telecom.registerPhoneAccount(
                PhoneAccount.builder(handle(context), "Chat Systems")
                    .setCapabilities(PhoneAccount.CAPABILITY_SELF_MANAGED)
                    .build()
            )
            val extras = Bundle().apply {
                putParcelable(TelecomManager.EXTRA_INCOMING_CALL_ADDRESS, Uri.fromParts("sip", "huddle", null))
                putBundle(
                    TelecomManager.EXTRA_INCOMING_CALL_EXTRAS,
                    Bundle().apply {
                        putString(EXTRA_OPENED, opened)
                        putString(EXTRA_TITLE, title)
                        putString(EXTRA_TEXT, text)
                    }
                )
            }
            telecom.addNewIncomingCall(handle(context), extras)
        } catch (error: Exception) {
            showRinging(context.applicationContext, opened, title, text)
        }
    }

    fun connection(context: Context, request: ConnectionRequest?): HuddleConnection {
        val extras = request?.extras?.getBundle(TelecomManager.EXTRA_INCOMING_CALL_EXTRAS)
        val connection = HuddleConnection(
            context.applicationContext,
            extras?.getString(EXTRA_OPENED) ?: "{}",
            extras?.getString(EXTRA_TITLE) ?: "Chat Systems",
            extras?.getString(EXTRA_TEXT) ?: "",
        )
        connection.setRinging()
        current = connection
        Handler(Looper.getMainLooper()).postDelayed({
            if (current === connection) connection.finish(DisconnectCause.MISSED)
        }, RING_MILLIS)
        return connection
    }

    fun failed(context: Context, request: ConnectionRequest?) {
        val extras = request?.extras?.getBundle(TelecomManager.EXTRA_INCOMING_CALL_EXTRAS) ?: return
        val opened = extras.getString(EXTRA_OPENED) ?: return
        showRinging(
            context.applicationContext,
            opened,
            extras.getString(EXTRA_TITLE) ?: "Chat Systems",
            extras.getString(EXTRA_TEXT) ?: "",
        )
    }

    fun showRinging(context: Context, opened: String, title: String, text: String) {
        val manager = context.getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Huddles ringing", NotificationManager.IMPORTANCE_HIGH).apply {
                    setSound(
                        RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE),
                        AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE).build()
                    )
                }
            )
        }
        val answer = PushService.opening(context, opened, NOTIFICATION)
        val decline = PendingIntent.getBroadcast(
            context, NOTIFICATION, Intent(context, DeclineReceiver::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        val caller = Person.Builder().setName(title).setImportant(true).build()
        val notification = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(PushService.icon(context))
            .setContentText(text)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setOngoing(true)
            .setTimeoutAfter(RING_MILLIS)
            .setFullScreenIntent(answer, true)
            .setStyle(NotificationCompat.CallStyle.forIncomingCall(caller, decline, answer))
            .build()
        manager.notify(NOTIFICATION, notification)
    }

    fun clear(context: Context) {
        context.getSystemService(NotificationManager::class.java).cancel(NOTIFICATION)
    }

    fun answered(context: Context) {
        val connection = current
        if (connection != null) connection.finish(DisconnectCause.LOCAL) else clear(context)
    }
}

class HuddleConnection(
    private val context: Context,
    private val opened: String,
    private val title: String,
    private val text: String,
) : Connection() {
    init {
        connectionProperties = PROPERTY_SELF_MANAGED
        audioModeIsVoip = true
        setAddress(Uri.fromParts("sip", "huddle", null), TelecomManager.PRESENTATION_ALLOWED)
        setCallerDisplayName(title, TelecomManager.PRESENTATION_ALLOWED)
    }

    override fun onShowIncomingCallUi() {
        Calls.showRinging(context, opened, title, text)
    }

    override fun onAnswer() {
        PushService.opening(context, opened, 7302).send()
        finish(DisconnectCause.LOCAL)
    }

    override fun onReject() {
        finish(DisconnectCause.REJECTED)
    }

    override fun onDisconnect() {
        finish(DisconnectCause.LOCAL)
    }

    fun finish(cause: Int) {
        Calls.clear(context)
        setDisconnected(DisconnectCause(cause))
        destroy()
        if (Calls.current === this) Calls.current = null
    }
}

class HuddleConnectionService : ConnectionService() {
    override fun onCreateIncomingConnection(account: PhoneAccountHandle?, request: ConnectionRequest?): Connection =
        Calls.connection(this, request)

    override fun onCreateIncomingConnectionFailed(account: PhoneAccountHandle?, request: ConnectionRequest?) {
        Calls.failed(this, request)
    }
}

class DeclineReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val connection = Calls.current
        if (connection != null) connection.onReject() else Calls.clear(context)
    }
}

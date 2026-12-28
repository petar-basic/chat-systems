package com.chatsystems.push

import android.content.Context
import android.os.Handler
import android.os.Looper
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging

object Registration {
    private const val PREFS = "chat_push"
    private const val FID = "fid"
    private const val WAIT_MILLIS = 20_000L
    private val waiting = mutableListOf<(String?) -> Unit>()

    fun stored(context: Context): String? =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(FID, null)

    fun arrived(context: Context, fid: String) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(FID, fid).apply()
        settle(fid)
    }

    private fun settle(fid: String?) {
        val done = synchronized(waiting) { waiting.toList().also { waiting.clear() } }
        done.forEach { it(fid) }
    }

    fun request(context: Context, done: (String?) -> Unit) {
        if (FirebaseApp.getApps(context).isEmpty()) return done(null)
        val first = synchronized(waiting) {
            waiting.add(done)
            waiting.size == 1
        }
        if (!first) return
        FirebaseMessaging.getInstance().register().addOnFailureListener { settle(null) }
        Handler(Looper.getMainLooper()).postDelayed({ settle(stored(context)) }, WAIT_MILLIS)
    }
}

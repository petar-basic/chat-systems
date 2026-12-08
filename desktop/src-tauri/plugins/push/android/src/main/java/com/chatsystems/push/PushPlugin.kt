package com.chatsystems.push

import android.app.Activity
import android.content.Intent
import android.webkit.WebView
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class ServerArgs {
    lateinit var server: String
}

@TauriPlugin
class PushPlugin(private val activity: Activity) : Plugin(activity) {
    private var pending: String? = null

    override fun load(webView: WebView) {
        take(activity.intent)
    }

    override fun onNewIntent(intent: Intent) {
        take(intent)
    }

    private fun take(intent: Intent?) {
        val opened = intent?.getStringExtra(EXTRA_OPENED) ?: return
        intent.removeExtra(EXTRA_OPENED)
        if (JSObject(opened).has("huddle")) Calls.answered(activity)
        pending = opened
        trigger("opened", JSObject(opened))
    }

    @Command
    fun register(invoke: Invoke) {
        val args = invoke.parseArgs(ServerArgs::class.java)
        Registration.request(activity) { token ->
            if (token == null) return@request invoke.resolve()
            val key = try {
                PushKeys(activity).forServer(args.server)
            } catch (error: Exception) {
                return@request invoke.resolve()
            }
            invoke.resolve(
                JSObject()
                    .put("platform", "android")
                    .put("token", token)
                    .put("keyId", key.keyId)
                    .put("p256dh", key.publicKey)
                    .put("auth", key.auth) as JSObject
            )
        }
    }

    @Command
    fun forget(invoke: Invoke) {
        val args = invoke.parseArgs(ServerArgs::class.java)
        PushKeys(activity).forget(args.server)
        invoke.resolve(JSObject().put("token", Registration.stored(activity)) as JSObject)
    }

    @Command
    fun takeOpened(invoke: Invoke) {
        val opened = pending
        pending = null
        if (opened == null) invoke.resolve() else invoke.resolve(JSObject(opened))
    }

    companion object {
        const val EXTRA_OPENED = "com.chatsystems.push.OPENED"
    }
}

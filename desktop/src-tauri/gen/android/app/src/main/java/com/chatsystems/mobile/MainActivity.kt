package com.chatsystems.mobile

import android.graphics.Color
import android.os.Bundle
import android.view.View
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    keepClearOfSystemBars(findViewById(android.R.id.content))
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webView.setBackgroundColor(Color.TRANSPARENT)
  }

  private fun keepClearOfSystemBars(content: View) {
    val pageTakesTopAndBottom = webViewForwardsSystemBars()
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val keyboard = insets.getInsets(KEYBOARD)
      val bars = insets.getInsets(BARS)
      val zeroed = WindowInsetsCompat.Builder(insets).setInsets(KEYBOARD, Insets.NONE)
      if (pageTakesTopAndBottom) {
        view.setPadding(bars.left, 0, bars.right, keyboard.bottom)
        for (type in intArrayOf(WindowInsetsCompat.Type.systemBars(), WindowInsetsCompat.Type.displayCutout())) {
          val edge = insets.getInsets(type)
          zeroed.setInsets(type, Insets.of(0, edge.top, 0, edge.bottom))
        }
      } else {
        view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, keyboard.bottom))
        zeroed.setInsets(BARS, Insets.NONE)
      }
      zeroed.build()
    }
  }

  private fun webViewForwardsSystemBars(): Boolean {
    val version = WebView.getCurrentWebViewPackage()?.versionName ?: return false
    return (version.substringBefore('.').toIntOrNull() ?: 0) >= 144
  }

  private companion object {
    val KEYBOARD = WindowInsetsCompat.Type.ime()
    val BARS = WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
  }
}

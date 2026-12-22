package app.panocraft

import android.os.Bundle
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  /** Room taken by the system's bars and the camera, in CSS pixels: top, right, bottom, left. */
  @Volatile private var insets = "0,0,0,0"

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }

  override fun onWebViewCreate(webView: WebView) {
    // asked by the page when it starts, then told when they change
    webView.addJavascriptInterface(object {
      @JavascriptInterface fun insets() = insets
    }, "Phone")
    ViewCompat.setOnApplyWindowInsetsListener(webView) { _, all ->
      val i = all.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      val d = resources.displayMetrics.density
      insets = listOf(i.top, i.right, i.bottom, i.left).joinToString(",") { (it / d).toString() }
      webView.evaluateJavascript("window.onInsets && onInsets('$insets')", null)
      all
    }
  }
}

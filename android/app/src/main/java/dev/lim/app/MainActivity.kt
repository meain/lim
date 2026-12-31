package dev.lim.app

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.foundation.layout.fillMaxSize
import androidx.core.view.WindowCompat

class MainActivity : ComponentActivity() {
    private val store: Store by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // Not again when the screen turns, or when brought back from the recents.
        if (savedInstanceState == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) take(intent)
        setContent {
            val dark = isSystemInDarkTheme()
            WindowCompat.getInsetsController(window, window.decorView).apply {
                isAppearanceLightStatusBars = !dark
                isAppearanceLightNavigationBars = !dark
            }
            LimTheme(dark) {
                Surface(Modifier.fillMaxSize()) {
                    App(store, Modifier.safeDrawingPadding().imePadding())
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    /** A pairing link, or images another app shares with this one. */
    private fun take(intent: Intent) {
        if (intent.action == Intent.ACTION_VIEW) {
            // Asked about first: any web page can open such a link.
            store.offered = intent.dataString?.let(::parsePairing)
            return
        }
        val images = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
            else -> return
        }
        if (images.isNotEmpty()) store.share(intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty(), images)
    }

    override fun onResume() {
        super.onResume()
        store.resume()
    }

    override fun onPause() {
        super.onPause()
        store.pause()
    }
}

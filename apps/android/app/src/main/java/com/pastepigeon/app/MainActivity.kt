package com.pastepigeon.app

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.mutableStateOf
import com.pastepigeon.app.ui.PastePigeonApp

class MainActivity : ComponentActivity() {
    /** Text handed to PastePigeon through the Android Share Sheet, if any. */
    private val pendingShare = mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        pendingShare.value = extractSharedText(intent)
        setContent {
            PastePigeonApp(
                sharedText = pendingShare.value,
                onSharedTextHandled = { pendingShare.value = null },
            )
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        pendingShare.value = extractSharedText(intent)
    }

    private fun extractSharedText(intent: Intent?): String? {
        if (intent?.action != Intent.ACTION_SEND) return null
        if (intent.type?.startsWith("text/") != true) return null
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString() ?: return null
        return text.takeIf { it.isNotBlank() }
    }
}

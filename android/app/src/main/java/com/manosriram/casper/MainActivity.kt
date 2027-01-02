package com.manosriram.casper

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        Casper.init(applicationContext)
        if (Casper.host != null && Casper.prefs.getBoolean("bridge", false)) BridgeService.start(applicationContext)
        setContent {
            CasperTheme {
                var settings by rememberSaveable { mutableStateOf(false) }
                BackHandler(settings) { settings = false }
                Box(Modifier.fillMaxSize().background(Tok.bg).safeDrawingPadding()) {
                    when {
                        Casper.host == null -> PairScreen()
                        settings -> BridgeScreen { settings = false }
                        else -> ChatScreen { settings = true }
                    }
                }
            }
        }
    }
}

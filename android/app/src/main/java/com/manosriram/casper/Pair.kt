package com.manosriram.casper

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

/** Pairs with casper on the Mac, using the address and code it shows in Settings › General › Phone. */
@Composable
fun PairScreen() {
    var address by rememberSaveable { mutableStateOf("") }
    var code by rememberSaveable { mutableStateOf("") }
    var busy by rememberSaveable { mutableStateOf(false) }
    var problem by rememberSaveable { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    Column(
        Modifier.fillMaxSize().background(Tok.bg).verticalScroll(rememberScrollState()).imePadding().padding(24.dp, 48.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        T("Pair with casper", size = 20.sp, weight = Medium)
        T("On your Mac, open casper’s Settings › General and turn on Phone. Enter the address and code it shows.", color = Tok.fg2)
        Field("Address", address, "100.91.229.18", KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false, imeAction = ImeAction.Next)) { address = it }
        Field("Code", code, "K7QM-2XPA-9DRT", KeyboardOptions(KeyboardCapitalization.Characters, false, imeAction = ImeAction.Done), mono = true) { code = it }
        problem?.let { T(it, color = Tok.bad) }
        Button(if (busy) "Pairing…" else "Pair", Modifier.fillMaxWidth(), primary = true, enabled = !busy && address.isNotBlank() && code.isNotBlank()) {
            busy = true
            problem = null
            scope.launch {
                problem = Casper.pair(address, code)
                busy = false
            }
        }
        T("Both need to be on the same tailnet. casper only listens on your Mac’s Tailscale address.", size = 12.sp, color = Tok.fg3)
    }
}

@Composable
fun Field(label: String, value: String, hint: String, keyboard: KeyboardOptions, mono: Boolean = false, set: (String) -> Unit) {
    val shape = RoundedCornerShape(8.dp)
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        T(label, size = 12.sp, color = Tok.fg2)
        BasicTextField(
            value, set,
            Modifier.fillMaxWidth().border(1.dp, Tok.ctl, shape).padding(12.dp, 12.dp).semantics { contentDescription = label },
            textStyle = TextStyle(Tok.fg, 16.sp, fontFamily = if (mono) FontFamily.Monospace else null),
            keyboardOptions = keyboard, singleLine = true, cursorBrush = SolidColor(Tok.live),
            decorationBox = { inner -> if (value.isEmpty()) T(hint, size = 16.sp, color = Tok.fg3, mono = mono); inner() },
        )
    }
}

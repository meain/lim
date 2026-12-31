package dev.lim.app

// Pairing with a server.

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp

@Composable
fun Pair(store: Store) {
    var pasted by rememberSaveable { mutableStateOf("") }
    var url by rememberSaveable { mutableStateOf("") }
    // Not saved: the token stays out of the instance state.
    var token by remember { mutableStateOf("") }
    val typed = parsePairing("$url token=$token")
    val pairing = parsePairing(pasted) ?: typed.takeIf { url.startsWith("ws://") && token.isNotBlank() }
    TopBar("Lim", null)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Pair with your computer", style = MaterialTheme.typography.titleLarge)
        Text("Press Space l in Lim there and scan the code with the camera. Or run lim-server pair and paste what it prints.")
        OutlinedTextField(pasted, { pasted = it }, Modifier.fillMaxWidth(), label = { Text("Pasted output") }, minLines = 2, maxLines = 5)
        Dim("or type them")
        OutlinedTextField(url, { url = it.trim() }, Modifier.fillMaxWidth(), label = { Text("ws://host:7340") }, singleLine = true)
        OutlinedTextField(
            token, { token = it.trim() }, Modifier.fillMaxWidth(), label = { Text("Token") },
            singleLine = true, visualTransformation = PasswordVisualTransformation(),
        )
        pairing?.let { Dim(if (it.remote) "Will connect from anywhere, end-to-end encrypted" else "Will connect to ${it.url}") }
        store.refusal?.let { Text(it, color = LocalPalette.current.bad) }
        FlatButton({ store.pair(pairing!!) }, enabled = pairing != null, modifier = Modifier.fillMaxWidth()) { Text("Pair") }
        Dim(
            "A pairing link is encrypted. A ws:// address is not, so anyone on the network can read its token: " +
                "use it only on a network you trust.",
        )
    }
}

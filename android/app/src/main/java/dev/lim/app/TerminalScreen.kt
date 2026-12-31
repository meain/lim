package dev.lim.app

// A terminal: the rows the server sent, keys a phone lacks and a command line.
// The phone never resizes it, so wide screens scroll sideways.

import android.graphics.Paint
import android.graphics.Typeface
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch

@Composable
fun ColumnScope.Terminal(store: Store, node: Node, detail: Detail) {
    val ended = ended(node)
    val screen = detail.screen
    val frozen = detail.frozen
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    fun newest() {
        store.live(node.id)
        scope.launch { list.scrollToItem(0) }
    }
    // The text as it was when selecting began, so that output does not move it.
    var selecting by remember(node.id) { mutableStateOf<String?>(null) }
    selecting?.let { text ->
        Selecting(text) { selecting = null }
        return
    }
    BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
        if (screen == null) {
            Dim("Loading…", Modifier.padding(12.dp))
            return@BoxWithConstraints
        }
        val shown = remember(screen, frozen) { frozen ?: used(screen.lines, screen.cursor) }
        val cursor = screen.cursor.takeIf { ended == null && frozen == null }
        val density = LocalDensity.current
        val paint = remember(density) {
            Paint(Paint.ANTI_ALIAS_FLAG).apply {
                typeface = Typeface.MONOSPACE
                textSize = with(density) { 12.5.sp.toPx() }
            }
        }
        val cell = paint.measureText("m")
        val height = with(density) { 16.sp.toDp() }
        val width = with(density) { (cell * screen.cols).toDp() }
        Column(Modifier.fillMaxHeight().horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp)) {
            // From the bottom up, so that it stays on the newest line by itself
            // and older lines arrive without moving what is being read.
            LazyColumn(
                Modifier.width(maxOf(width, this@BoxWithConstraints.maxWidth - 16.dp)).fillMaxHeight(),
                state = list, reverseLayout = true, verticalArrangement = Arrangement.Top,
            ) {
                items(shown.size) { i ->
                    val row = shown.size - 1 - i
                    TerminalLine(shown[row], cursor?.takeIf { it.row == row }, paint, cell, Modifier.width(width).height(height))
                }
                if (frozen == null && screen.history > 0) {
                    item {
                        LinkButton({ store.older(node.id) }, enabled = store.connected) { Text("Older lines") }
                    }
                }
            }
        }
        if (frozen != null) {
            SecondaryButton(::newest, Modifier.align(Alignment.TopEnd).padding(8.dp)) { Text("Newest") }
        }
    }
    HorizontalDivider(color = LocalPalette.current.line)
    if (ended != null) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Dim(ended, Modifier.weight(1f))
            SecondaryButton(
                { newest(); store.send(Commands.restartTerminal(node.id)) },
                enabled = store.connected,
            ) { Text("Start again") }
        }
        return
    }
    TerminalInput(
        store.connected, screen?.appCursor == true, screen?.bracketedPaste == true,
        select = { screen?.let { selecting = plainText(frozen ?: used(it.lines, it.cursor)) } },
    ) {
        newest()
        store.input(node.id, it)
    }
}

/** The screen as plain text, for the system's selection. */
@Composable
private fun ColumnScope.Selecting(text: String, done: () -> Unit) {
    val clipboard = LocalClipboardManager.current
    BackHandler(onBack = done)
    // It opens at the newest lines.
    Box(
        Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState(), reverseScrolling = true)
            .horizontalScroll(rememberScrollState()).padding(8.dp),
    ) {
        SelectionContainer { Text(text, style = Code, softWrap = false) }
    }
    HorizontalDivider(color = LocalPalette.current.line)
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Dim("Hold a word to select", Modifier.weight(1f))
        LinkButton({ clipboard.setText(AnnotatedString(text)); done() }) { Labelled(R.drawable.ic_copy, "Copy all") }
        FlatButton(done) { Text("Done") }
    }
}

/** The key bar and the command line. */
@Composable
private fun TerminalInput(
    connected: Boolean, appCursor: Boolean, bracketedPaste: Boolean, select: () -> Unit, send: (String) -> Unit,
) {
    val clipboard = LocalClipboardManager.current
    var ctrl by rememberSaveable { mutableStateOf(false) }
    var text by rememberSaveable(stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue()) }

    @Composable
    fun Press(label: String, data: () -> String) {
        LinkButton(
            { send(data()); ctrl = false },
            enabled = connected, contentPadding = PaddingValues(horizontal = 12.dp),
        ) { Text(label) }
    }

    @Composable
    fun Press(label: String, key: Key) = Press(label) { keyData(key, ctrl, appCursor) }

    // Typed text is dropped while disconnected, so it waits here instead.
    fun submit() {
        if (!connected) return
        send(text.text + "\r")
        text = TextFieldValue()
        ctrl = false
    }

    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Press("Esc", Key.Esc)
        Press("Tab", Key.Tab)
        FilterChip(ctrl, { ctrl = !ctrl }, { Text("Ctrl") })
        Press("↑", Key.Up)
        Press("↓", Key.Down)
        Press("←", Key.Left)
        Press("→", Key.Right)
        Press("^C") { "\u0003" }
        LinkButton(
            { clipboard.getText()?.text?.takeIf { it.isNotEmpty() }?.let { send(pasted(it, bracketedPaste)) } },
            enabled = connected, contentPadding = PaddingValues(horizontal = 12.dp),
        ) { Text("Paste") }
        LinkButton(select, contentPadding = PaddingValues(horizontal = 12.dp)) { Text("Copy…") }
        Press("^D") { "\u0004" }
        Press("^Z") { "\u001a" }
        Press("Home", Key.Home)
        Press("End", Key.End)
        Press("PgUp", Key.PageUp)
        Press("PgDn", Key.PageDown)
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.Bottom) {
        OutlinedTextField(
            text,
            { next ->
                val c = if (ctrl) typed(text.text, next.text) else null
                val data = c?.let(::control)
                if (c != null) ctrl = false
                // A character that went out with Control stays out of the line.
                if (data != null && connected) send(data) else text = next
            },
            Modifier.weight(1f), singleLine = true, textStyle = Code,
            placeholder = { Text(if (ctrl) "Ctrl + …" else "Command") },
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false,
                keyboardType = KeyboardType.Ascii, imeAction = ImeAction.Send,
            ),
            keyboardActions = KeyboardActions(onSend = { submit() }),
        )
        LinkButton(::submit, enabled = connected) { Text("Send") }
    }
}

/** One row, each run at its own column, with the cursor if it is on it. */
@Composable
private fun TerminalLine(line: Line, cursor: Cursor?, paint: Paint, cell: Float, modifier: Modifier) {
    val p = LocalPalette.current
    fun color(c: TermColor) = when (c) {
        is TermColor.Indexed -> Color(0xff000000.toInt() or ansi(c.index, p.dark))
        is TermColor.Rgb -> Color(0xff000000.toInt() or c.rgb)
    }
    Canvas(modifier) {
        val baseline = (size.height - paint.ascent() - paint.descent()) / 2
        fun draw(text: String, col: Int, ink: Color, flags: Int) {
            paint.color = ink.toArgb()
            paint.typeface = Typeface.create(
                Typeface.MONOSPACE,
                (if (flags and Flags.BOLD != 0) Typeface.BOLD else 0) or (if (flags and Flags.ITALIC != 0) Typeface.ITALIC else 0),
            )
            paint.isUnderlineText = flags and Flags.UNDERLINE != 0
            paint.isStrikeThruText = flags and Flags.STRIKE != 0
            drawIntoCanvas { it.nativeCanvas.drawText(text, col * cell, baseline, paint) }
        }
        // The text's colour and what is behind it.
        fun colors(run: Run): Pair<Color, Color?> {
            val fg = run.fg?.let(::color)
            val bg = run.bg?.let(::color)
            val inverse = run.flags and Flags.INVERSE != 0
            val ink = if (inverse) bg ?: p.surface else fg ?: p.ink
            val back = if (inverse) fg ?: p.ink else bg
            return (if (run.flags and Flags.DIM != 0) ink.copy(alpha = 0.6f) else ink) to back
        }
        for (run in line.runs) {
            val (ink, back) = colors(run)
            val cells = if (run.flags and Flags.WIDE != 0) 2 else run.text.codePointCount(0, run.text.length)
            if (back != null) drawRect(back, Offset(run.col * cell, 0f), Size(cells * cell, size.height))
            for ((col, text) in pieces(run)) draw(text, col, ink, run.flags)
        }
        if (cursor != null) {
            val x = cursor.col * cell
            val thick = 2.dp.toPx()
            when (cursor.shape) {
                "bar" -> drawRect(p.ink, Offset(x, 0f), Size(thick, size.height))
                "underline" -> drawRect(p.ink, Offset(x, size.height - thick), Size(cell, thick))
                else -> {
                    drawRect(p.ink, Offset(x, 0f), Size(cell, size.height))
                    // The character under it, in the background's colour.
                    for (run in line.runs) {
                        val under = pieces(run).firstNotNullOfOrNull { (col, text) ->
                            // ASCII is a character a cell; other pieces are one cell's whole text.
                            if (text.all { it <= '~' }) text.getOrNull(cursor.col - col)?.toString()
                            else text.takeIf { col == cursor.col }
                        }
                        if (under != null) draw(under, cursor.col, p.surface, run.flags and (Flags.BOLD or Flags.ITALIC))
                    }
                }
            }
        }
    }
}

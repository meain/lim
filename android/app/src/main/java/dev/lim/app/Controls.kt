package dev.lim.app

// The desktop's flat buttons and menus, which Material would round into pills.

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.RowScope
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

private val Pad = PaddingValues(horizontal = 14.dp, vertical = 6.dp)

@Composable
fun FlatButton(
    onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true,
    contentPadding: PaddingValues = Pad, content: @Composable RowScope.() -> Unit,
) = Button(onClick, modifier, enabled, Flat, contentPadding = contentPadding, content = content)

@Composable
fun SecondaryButton(
    onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true,
    contentPadding: PaddingValues = Pad, content: @Composable RowScope.() -> Unit,
) = OutlinedButton(
    onClick, modifier, enabled, Flat,
    colors = ButtonDefaults.outlinedButtonColors(contentColor = LocalPalette.current.ink),
    border = BorderStroke(1.dp, LocalPalette.current.edge),
    contentPadding = contentPadding, content = content,
)

@Composable
fun LinkButton(
    onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true,
    contentPadding: PaddingValues = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
    content: @Composable RowScope.() -> Unit,
) = TextButton(onClick, modifier, enabled, Flat, contentPadding = contentPadding, content = content)

/** A menu on the surface with an edge, and no shadow to speak of. */
@Composable
fun Menu(open: Boolean, close: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    val p = LocalPalette.current
    DropdownMenu(
        open, close, containerColor = p.surface, shape = Flat, border = BorderStroke(1.dp, p.edge),
        content = content,
    )
}

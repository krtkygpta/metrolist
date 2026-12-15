package com.metrolist.android.watch

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.metrolist.android.R
import com.metrolist.shared.ui.icons.MetrolistIcons
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
internal fun WatchOutputButton(modifier: Modifier) {
    // The link timestamp changes on every incoming message. Only observe routing changes here.
    val routes = remember { WatchLinkState.status.map { it.copy(lastFrameAt = 0L) }.distinctUntilChanged() }
    val status by routes.collectAsStateWithLifecycle(WatchLinkStatus())
    if (!status.enabled) return
    var visible by remember { mutableStateOf(false) }
    val connected = status.phase == WatchLinkPhase.CONNECTED && !status.installRunning
    val streaming = connected && status.selectedRoute == WatchOutputs.ID_WATCH
    val context = androidx.compose.ui.platform.LocalContext.current
    val colors = MaterialTheme.colorScheme
    FilledIconButton(
        modifier = modifier,
        onClick = {
            if (!connected && !status.installRunning) WatchLinkService.reconnect(context)
            visible = true
        },
        colors =
            IconButtonDefaults.filledIconButtonColors(
                containerColor = if (streaming) colors.primary else colors.surfaceVariant.copy(alpha = 0.5f),
                contentColor = if (streaming) colors.onPrimary else colors.onSurfaceVariant,
            ),
    ) {
        Icon(
            if (streaming) MetrolistIcons.Outlined.Watch else MetrolistIcons.Outlined.Devices,
            stringResource(R.string.watch_play_on),
            Modifier.size(20.dp),
        )
    }
    if (!visible) return
    LaunchedEffect(connected) {
        if (connected) WatchLinkState.routeRequests.emit(null)
    }
    ModalBottomSheet(onDismissRequest = { visible = false }) {
        Column(
            modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                stringResource(R.string.watch_play_on),
                style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(bottom = 12.dp),
            )
            if (!connected || status.routes.isEmpty()) {
                Text(stringResource(if (connected) R.string.watch_link_connecting else R.string.watch_link_waiting))
            } else {
                for ((index, row) in status.routes.withIndex()) {
                    val watch = row.kind == WatchProtocol.OUT_WATCH
                    val selected = row.id == status.selectedRoute
                    val enabled = status.pendingRoute == null && (!watch || status.canStream)
                    val top = if (index == 0) 22.dp else 5.dp
                    val bottom = if (index == status.routes.lastIndex) 22.dp else 5.dp
                    val label =
                        when (row.kind) {
                            WatchProtocol.OUT_PHONE -> stringResource(R.string.watch_this_phone)
                            WatchProtocol.OUT_WATCH -> status.deviceName ?: stringResource(R.string.watch_link_title)
                            else -> row.name
                        }
                    ListItem(
                        headlineContent = { Text(label) },
                        supportingContent =
                            if (watch && selected && status.buffering) {
                                { Text(stringResource(R.string.watch_buffering)) }
                            } else {
                                null
                            },
                        leadingContent = {
                            val icon =
                                when (row.kind) {
                                    WatchProtocol.OUT_PHONE -> MetrolistIcons.Outlined.PhoneAndroid
                                    WatchProtocol.OUT_WATCH -> MetrolistIcons.Outlined.Watch
                                    WatchProtocol.OUT_CAST -> MetrolistIcons.Outlined.Cast
                                    else -> MetrolistIcons.Outlined.Headphones
                                }
                            Icon(icon, null)
                        },
                        colors =
                            ListItemDefaults.colors(
                                containerColor = if (selected) colors.secondaryContainer else colors.surfaceContainerHigh,
                                headlineColor = if (selected) colors.onSecondaryContainer else colors.onSurface,
                            ),
                        trailingContent = {
                            if (row.id == status.pendingRoute || (watch && selected && status.buffering)) {
                                CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                            } else if (selected) {
                                Icon(MetrolistIcons.Filled.Check, null)
                            }
                        },
                        modifier =
                            Modifier
                                .alpha(if (watch && !status.canStream && !selected) 0.5f else 1f)
                                .clip(RoundedCornerShape(top, top, bottom, bottom))
                                .selectable(selected, enabled, Role.RadioButton) {
                                    if (!selected && !WatchLinkState.routeRequests.tryEmit(row)) {
                                        WatchLinkState.update { it.copy(routeFailed = true) }
                                    }
                                },
                    )
                }
                if (!status.canStream) Text(stringResource(R.string.watch_open_player))
            }
            if (status.routeFailed) Text(stringResource(R.string.watch_route_failed), color = colors.error)
        }
    }
}

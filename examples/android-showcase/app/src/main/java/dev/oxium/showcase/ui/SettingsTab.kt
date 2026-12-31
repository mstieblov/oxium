package dev.oxium.showcase.ui

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import dev.oxium.showcase.model.ThemeMode
import java.util.Locale

@Composable
fun SettingsTab(
    themeMode: ThemeMode,
    onThemeModeChange: (ThemeMode) -> Unit,
    compactMode: Boolean,
    onCompactModeChange: (Boolean) -> Unit,
    lastDeepLink: String,
    onResetAll: () -> Unit,
) {
    val context = LocalContext.current
    val config = LocalConfiguration.current
    val density = LocalDensity.current

    var clipboardInput by remember { mutableStateOf("oxium-clip-value") }
    var clipboardReadout by remember { mutableStateOf("(empty)") }
    var notifStatus by remember {
        mutableStateOf(checkNotificationPermission(context))
    }

    val permLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        notifStatus = if (granted) "GRANTED" else "DENIED"
    }

    val orientationText = if (config.orientation == Configuration.ORIENTATION_LANDSCAPE) {
        "LANDSCAPE"
    } else {
        "PORTRAIT"
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Spacer(modifier = Modifier.height(4.dp))
        Text(
            text = "Settings & Device",
            style = MaterialTheme.typography.headlineSmall,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("settings_header"),
        )
        Text(
            text = "Device environment, theme, clipboard, permissions, and deep links.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text("Appearance", style = MaterialTheme.typography.titleMedium)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    ThemeMode.entries.forEach { mode ->
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            RadioButton(
                                selected = themeMode == mode,
                                onClick = { onThemeModeChange(mode) },
                                modifier = Modifier
                                    .testTag("theme_radio_${mode.name.lowercase()}")
                                    .semantics { contentDescription = "Theme ${mode.label}" },
                            )
                            Text(mode.label, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
                Text(
                    text = "Theme: ${themeMode.label}",
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.testTag("theme_status_label"),
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Compact Spacing")
                    Switch(
                        checked = compactMode,
                        onCheckedChange = onCompactModeChange,
                        modifier = Modifier
                            .testTag("compact_mode_switch")
                            .semantics { contentDescription = "Compact Spacing Toggle" },
                    )
                }
            }
        }

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text("Device Readout", style = MaterialTheme.typography.titleMedium)
                Text(
                    text = "Orientation: $orientationText",
                    modifier = Modifier.testTag("orientation_label"),
                )
                Text(
                    text = "Font Scale: ${String.format(Locale.US, "%.2f", density.fontScale)}",
                    modifier = Modifier.testTag("font_scale_label"),
                )
                Text(
                    text = "Locale: ${Locale.getDefault().toLanguageTag()}",
                    modifier = Modifier.testTag("locale_label"),
                )
                Text(
                    text = "Deep Link: $lastDeepLink",
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.testTag("deep_link_label"),
                )
            }
        }

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text("Clipboard", style = MaterialTheme.typography.titleMedium)
                OutlinedTextField(
                    value = clipboardInput,
                    onValueChange = { clipboardInput = it },
                    label = { Text("Clipboard Text") },
                    singleLine = true,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("clipboard_input"),
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = {
                            val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                            cm.setPrimaryClip(ClipData.newPlainText("oxium", clipboardInput))
                            clipboardReadout = "COPIED: $clipboardInput"
                        },
                        modifier = Modifier
                            .weight(1f)
                            .testTag("clipboard_write_btn"),
                    ) {
                        Text("Copy")
                    }
                    OutlinedButton(
                        onClick = {
                            val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                            val text = cm.primaryClip
                                ?.takeIf { it.itemCount > 0 }
                                ?.getItemAt(0)
                                ?.coerceToText(context)
                                ?.toString()
                            clipboardReadout = text ?: "(empty)"
                        },
                        modifier = Modifier
                            .weight(1f)
                            .testTag("clipboard_read_btn"),
                    ) {
                        Text("Read")
                    }
                }
                Text(
                    text = clipboardReadout,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.testTag("clipboard_value_label"),
                )
            }
        }

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text("Permissions & State", style = MaterialTheme.typography.titleMedium)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "Notifications: $notifStatus",
                        modifier = Modifier.testTag("notif_permission_status_label"),
                    )
                    Button(
                        onClick = {
                            notifStatus = checkNotificationPermission(context)
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && notifStatus != "GRANTED") {
                                permLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                            }
                        },
                        modifier = Modifier.testTag("request_notif_permission_btn"),
                    ) {
                        Text("Check / Request")
                    }
                }
                OutlinedButton(
                    onClick = onResetAll,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("reset_state_btn"),
                ) {
                    Text("Reset App State")
                }
            }
        }

        Spacer(modifier = Modifier.height(16.dp))
    }
}

private fun checkNotificationPermission(context: Context): String {
    return if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
        "NOT_REQUIRED"
    } else if (ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
    ) {
        "GRANTED"
    } else {
        "DENIED"
    }
}

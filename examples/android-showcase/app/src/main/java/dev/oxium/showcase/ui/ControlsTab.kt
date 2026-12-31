@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalComposeUiApi::class)

package dev.oxium.showcase.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt

@Composable
fun ControlsTab(
    compactMode: Boolean,
    onShowSnackbar: (String) -> Unit,
    resetToken: Int,
) {
    var email by remember(resetToken) { mutableStateOf("") }
    var password by remember(resetToken) { mutableStateOf("") }
    var formStatus by remember(resetToken) { mutableStateOf("Ready") }
    var featureEnabled by remember(resetToken) { mutableStateOf(false) }
    var termsAccepted by remember(resetToken) { mutableStateOf(false) }
    var selectedTier by remember(resetToken) { mutableStateOf("free") }
    var priority by remember(resetToken) { mutableFloatStateOf(3f) }
    var chipAndroid by remember(resetToken) { mutableStateOf(true) }
    var chipIos by remember(resetToken) { mutableStateOf(false) }
    var chipNetmock by remember(resetToken) { mutableStateOf(true) }
    var envExpanded by remember(resetToken) { mutableStateOf(false) }
    var selectedEnv by remember(resetToken) { mutableStateOf("staging") }
    var showDialog by remember(resetToken) { mutableStateOf(false) }
    var dialogOutcome by remember(resetToken) { mutableStateOf("none") }
    var showSheet by remember(resetToken) { mutableStateOf(false) }
    var sheetSelection by remember(resetToken) { mutableStateOf("none") }

    val catalogItems = remember {
        (0 until 20).map { idx -> "Catalog Item #$idx" to "Deterministic row payload $idx" }
    }
    val spacing = if (compactMode) 6.dp else 12.dp
    val envOptions = listOf("staging", "production", "local")

    LazyColumn(
        modifier = Modifier
            .fillMaxSize()
            .testTag("catalog_list")
            .padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(spacing),
    ) {
        item {
            Spacer(modifier = Modifier.height(4.dp))
            Text(
                text = "Controls & Forms",
                style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.testTag("controls_header"),
            )
            Text(
                text = "Native Compose semantics, dialogs, sheets, and scrolling.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }

        item {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text("Form Validation", style = MaterialTheme.typography.titleMedium)
                    OutlinedTextField(
                        value = email,
                        onValueChange = { email = it },
                        label = { Text("Email") },
                        placeholder = { Text("qa@oxium.dev") },
                        singleLine = true,
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("email_input"),
                    )
                    OutlinedTextField(
                        value = password,
                        onValueChange = { password = it },
                        label = { Text("Password") },
                        placeholder = { Text("Min 6 characters") },
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("password_input"),
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Button(
                            onClick = {
                                formStatus = when {
                                    !email.contains("@") -> "ERROR: Invalid email"
                                    password.length < 6 -> "ERROR: Password too short"
                                    !termsAccepted -> "ERROR: Accept terms first"
                                    else -> "VALID: $email ($selectedTier/$selectedEnv)"
                                }
                            },
                            modifier = Modifier.testTag("validate_form_btn"),
                        ) {
                            Text("Validate")
                        }
                        Text(
                            text = formStatus,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier
                                .testTag("form_status_banner")
                                .padding(start = 12.dp),
                        )
                    }
                }
            }
        }

        item {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Toggles, Sliders & Selection", style = MaterialTheme.typography.titleMedium)

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Feature Flag")
                        Switch(
                            checked = featureEnabled,
                            onCheckedChange = { featureEnabled = it },
                            modifier = Modifier
                                .testTag("feature_flag_switch")
                                .semantics { contentDescription = "Feature Flag Toggle" },
                        )
                    }

                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Checkbox(
                            checked = termsAccepted,
                            onCheckedChange = { termsAccepted = it },
                            modifier = Modifier
                                .testTag("terms_checkbox")
                                .semantics { contentDescription = "Accept Terms Checkbox" },
                        )
                        Text("Accept Terms & Conditions")
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        listOf("free" to "Free", "pro" to "Pro", "enterprise" to "Ent").forEach { (id, label) ->
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                RadioButton(
                                    selected = selectedTier == id,
                                    onClick = { selectedTier = id },
                                    modifier = Modifier
                                        .testTag("tier_radio_$id")
                                        .semantics { contentDescription = "Tier $label" },
                                )
                                Text(label, style = MaterialTheme.typography.bodySmall)
                            }
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Priority")
                        Text(
                            text = "${priority.roundToInt()}",
                            fontWeight = FontWeight.Bold,
                            modifier = Modifier.testTag("priority_value_label"),
                        )
                    }
                    Slider(
                        value = priority,
                        onValueChange = { priority = it },
                        valueRange = 1f..5f,
                        steps = 3,
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("priority_slider")
                            .semantics { contentDescription = "Priority Slider" },
                    )

                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(
                            selected = chipAndroid,
                            onClick = { chipAndroid = !chipAndroid },
                            label = { Text("Android") },
                            modifier = Modifier.testTag("chip_android"),
                        )
                        FilterChip(
                            selected = chipIos,
                            onClick = { chipIos = !chipIos },
                            label = { Text("iOS") },
                            modifier = Modifier.testTag("chip_ios"),
                        )
                        FilterChip(
                            selected = chipNetmock,
                            onClick = { chipNetmock = !chipNetmock },
                            label = { Text("NetMock") },
                            modifier = Modifier.testTag("chip_netmock"),
                        )
                    }

                    ExposedDropdownMenuBox(
                        expanded = envExpanded,
                        onExpandedChange = { envExpanded = !envExpanded },
                    ) {
                        OutlinedTextField(
                            value = selectedEnv,
                            onValueChange = {},
                            readOnly = true,
                            label = { Text("Environment") },
                            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = envExpanded) },
                            modifier = Modifier
                                .menuAnchor()
                                .fillMaxWidth()
                                .testTag("env_dropdown_trigger"),
                        )
                        ExposedDropdownMenu(
                            expanded = envExpanded,
                            onDismissRequest = { envExpanded = false },
                            modifier = Modifier.semantics { testTagsAsResourceId = true },
                        ) {
                            envOptions.forEach { env ->
                                DropdownMenuItem(
                                    text = { Text(env) },
                                    onClick = {
                                        selectedEnv = env
                                        envExpanded = false
                                    },
                                    modifier = Modifier.testTag("env_dropdown_option_$env"),
                                )
                            }
                        }
                    }
                }
            }
        }

        item {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Overlays & Feedback", style = MaterialTheme.typography.titleMedium)
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Button(
                            onClick = { showDialog = true },
                            modifier = Modifier
                                .weight(1f)
                                .testTag("open_dialog_btn"),
                        ) {
                            Text("Dialog")
                        }
                        OutlinedButton(
                            onClick = { showSheet = true },
                            modifier = Modifier
                                .weight(1f)
                                .testTag("open_sheet_btn"),
                        ) {
                            Text("Sheet")
                        }
                        OutlinedButton(
                            onClick = { onShowSnackbar("Oxium snackbar fired!") },
                            modifier = Modifier
                                .weight(1f)
                                .testTag("show_snackbar_btn"),
                        ) {
                            Text("Snack")
                        }
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = "Dialog: $dialogOutcome",
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.testTag("dialog_result_label"),
                        )
                        Text(
                            text = "Sheet: $sheetSelection",
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.testTag("sheet_result_label"),
                        )
                    }
                }
            }
        }

        item {
            Text(
                text = "Scrollable Catalog (20 items)",
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(top = 4.dp),
            )
        }

        items(catalogItems.indices.toList()) { idx ->
            val (title, subtitle) = catalogItems[idx]
            Card(
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("catalog_item_$idx"),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
            ) {
                Column(modifier = Modifier.padding(12.dp)) {
                    Text(title, fontWeight = FontWeight.Medium)
                    Text(
                        subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }

        item { Spacer(modifier = Modifier.height(16.dp)) }
    }

    if (showDialog) {
        AlertDialog(
            onDismissRequest = {
                showDialog = false
                dialogOutcome = "dismissed"
            },
            modifier = Modifier.semantics { testTagsAsResourceId = true },
            title = { Text("Confirm Action", modifier = Modifier.testTag("dialog_title")) },
            text = { Text("This dialog exposes Compose testTags as resource IDs.") },
            confirmButton = {
                Button(
                    onClick = {
                        showDialog = false
                        dialogOutcome = "confirmed"
                    },
                    modifier = Modifier.testTag("dialog_confirm_btn"),
                ) {
                    Text("Confirm")
                }
            },
            dismissButton = {
                TextButton(
                    onClick = {
                        showDialog = false
                        dialogOutcome = "cancelled"
                    },
                    modifier = Modifier.testTag("dialog_cancel_btn"),
                ) {
                    Text("Cancel")
                }
            },
        )
    }

    if (showSheet) {
        val sheetState = rememberModalBottomSheetState()
        ModalBottomSheet(
            onDismissRequest = { showSheet = false },
            sheetState = sheetState,
            modifier = Modifier.semantics { testTagsAsResourceId = true },
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 12.dp)
                    .semantics { testTagsAsResourceId = true },
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text("Select Option", style = MaterialTheme.typography.titleLarge)
                Button(
                    onClick = {
                        sheetSelection = "alpha"
                        showSheet = false
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("sheet_item_alpha"),
                ) {
                    Text("Alpha Channel")
                }
                OutlinedButton(
                    onClick = {
                        sheetSelection = "beta"
                        showSheet = false
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("sheet_item_beta"),
                ) {
                    Text("Beta Channel")
                }
                TextButton(
                    onClick = { showSheet = false },
                    modifier = Modifier
                        .align(Alignment.End)
                        .testTag("sheet_dismiss_btn"),
                ) {
                    Text("Close")
                }
                Spacer(modifier = Modifier.height(16.dp))
            }
        }
    }
}

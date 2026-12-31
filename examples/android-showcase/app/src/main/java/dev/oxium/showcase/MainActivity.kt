@file:OptIn(ExperimentalComposeUiApi::class)

package dev.oxium.showcase

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Cloud
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.SyncAlt
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import dev.oxium.showcase.model.ShowcaseTab
import dev.oxium.showcase.model.ThemeMode
import dev.oxium.showcase.net.ShowcaseClient
import dev.oxium.showcase.ui.ControlsTab
import dev.oxium.showcase.ui.GraphQlTab
import dev.oxium.showcase.ui.NetMockTab
import dev.oxium.showcase.ui.SettingsTab
import dev.oxium.showcase.ui.WebSocketTab
import dev.oxium.showcase.ui.theme.OxiumShowcaseTheme
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val client = ShowcaseClient()
    private val activeDeepLink = mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) {
            handleDeepLink(intent)
        }

        setContent {
            val deepLink by activeDeepLink
            OxiumShowcaseApp(
                client = client,
                incomingDeepLink = deepLink,
                onDeepLinkConsumed = { activeDeepLink.value = null },
            )
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleDeepLink(intent)
    }

    override fun onDestroy() {
        super.onDestroy()
        client.shutdown()
    }

    private fun handleDeepLink(intent: Intent?) {
        val uri = intent?.data ?: return
        if (uri.scheme == "oxium" && uri.host == "showcase") {
            activeDeepLink.value = uri.toString()
        }
    }
}

@Composable
private fun OxiumShowcaseApp(
    client: ShowcaseClient,
    incomingDeepLink: String?,
    onDeepLinkConsumed: () -> Unit,
) {
    var selectedTab by rememberSaveable { mutableStateOf(ShowcaseTab.CONTROLS) }
    var themeMode by rememberSaveable { mutableStateOf(ThemeMode.SYSTEM) }
    var compactMode by rememberSaveable { mutableStateOf(false) }
    var lastDeepLink by remember { mutableStateOf("none") }
    var deepLinkPostId by remember { mutableStateOf<Int?>(null) }
    var resetToken by remember { mutableIntStateOf(0) }
    val snackbarHostState = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()

    LaunchedEffect(incomingDeepLink) {
        if (incomingDeepLink != null) {
            lastDeepLink = incomingDeepLink
            val segments = Uri.parse(incomingDeepLink).pathSegments
            val route = segments.firstOrNull().orEmpty()
            selectedTab = ShowcaseTab.entries.firstOrNull { it.route == route } ?: ShowcaseTab.CONTROLS
            deepLinkPostId = if (route == "netmock") segments.getOrNull(1)?.toIntOrNull() else null
            onDeepLinkConsumed()
        }
    }

    OxiumShowcaseTheme(themeMode = themeMode) {
        Scaffold(
            modifier = Modifier
                .fillMaxSize()
                .semantics { testTagsAsResourceId = true },
            snackbarHost = {
                SnackbarHost(
                    hostState = snackbarHostState,
                    modifier = Modifier.testTag("snackbar_host"),
                )
            },
            bottomBar = {
                NavigationBar(modifier = Modifier.testTag("bottom_nav_bar")) {
                    ShowcaseTab.entries.forEach { tab ->
                        val icon = when (tab) {
                            ShowcaseTab.CONTROLS -> Icons.Filled.Tune
                            ShowcaseTab.NETMOCK -> Icons.Filled.Cloud
                            ShowcaseTab.GRAPHQL -> Icons.Filled.Code
                            ShowcaseTab.WEBSOCKET -> Icons.Filled.SyncAlt
                            ShowcaseTab.SETTINGS -> Icons.Filled.Settings
                        }
                        NavigationBarItem(
                            selected = selectedTab == tab,
                            onClick = {
                                selectedTab = tab
                                if (tab != ShowcaseTab.NETMOCK) {
                                    deepLinkPostId = null
                                }
                            },
                            icon = { Icon(imageVector = icon, contentDescription = tab.label) },
                            label = { Text(tab.label) },
                            modifier = Modifier.testTag("nav_tab_${tab.route}"),
                        )
                    }
                }
            },
        ) { innerPadding ->
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding)
                    .semantics { testTagsAsResourceId = true },
            ) {
                when (selectedTab) {
                    ShowcaseTab.CONTROLS -> ControlsTab(
                        compactMode = compactMode,
                        onShowSnackbar = { msg ->
                            scope.launch { snackbarHostState.showSnackbar(msg) }
                        },
                        resetToken = resetToken,
                    )

                    ShowcaseTab.NETMOCK -> NetMockTab(
                        client = client,
                        deepLinkPostId = deepLinkPostId,
                        resetToken = resetToken,
                    )

                    ShowcaseTab.GRAPHQL -> GraphQlTab(
                        client = client,
                        resetToken = resetToken,
                    )

                    ShowcaseTab.WEBSOCKET -> WebSocketTab(
                        client = client,
                        resetToken = resetToken,
                    )

                    ShowcaseTab.SETTINGS -> SettingsTab(
                        themeMode = themeMode,
                        onThemeModeChange = { themeMode = it },
                        compactMode = compactMode,
                        onCompactModeChange = { compactMode = it },
                        lastDeepLink = lastDeepLink,
                        onResetAll = {
                            resetToken++
                            themeMode = ThemeMode.SYSTEM
                            compactMode = false
                            lastDeepLink = "none"
                            deepLinkPostId = null
                            selectedTab = ShowcaseTab.CONTROLS
                        },
                    )
                }
            }
        }
    }
}

import SwiftUI

@main
struct OxiumShowcaseApp: App {
    private let client = ShowcaseClient()

    @State private var selectedTab: ShowcaseTab = .controls
    @State private var themeMode: ThemeMode = .system
    @State private var compactMode = false
    @State private var lastDeepLink = "none"
    @State private var deepLinkPostId: Int?
    @State private var resetToken = 0
    @State private var snackbarMessage: String?

    var body: some Scene {
        WindowGroup {
            ZStack(alignment: .bottom) {
                TabView(selection: $selectedTab) {
                    ControlsTabView(
                        compactMode: compactMode,
                        resetToken: resetToken,
                        onShowSnackbar: { msg in
                            snackbarMessage = msg
                            DispatchQueue.main.asyncAfter(deadline: .now() + 2.5) {
                                if snackbarMessage == msg { snackbarMessage = nil }
                            }
                        }
                    )
                    .tabItem {
                        Label(ShowcaseTab.controls.label, systemImage: ShowcaseTab.controls.systemImage)
                            .accessibilityIdentifier("nav_tab_controls")
                    }
                    .tag(ShowcaseTab.controls)

                    NetMockTabView(
                        client: client,
                        deepLinkPostId: deepLinkPostId,
                        resetToken: resetToken
                    )
                    .tabItem {
                        Label(ShowcaseTab.netmock.label, systemImage: ShowcaseTab.netmock.systemImage)
                            .accessibilityIdentifier("nav_tab_netmock")
                    }
                    .tag(ShowcaseTab.netmock)

                    GraphQlTabView(
                        client: client,
                        resetToken: resetToken
                    )
                    .tabItem {
                        Label(ShowcaseTab.graphql.label, systemImage: ShowcaseTab.graphql.systemImage)
                            .accessibilityIdentifier("nav_tab_graphql")
                    }
                    .tag(ShowcaseTab.graphql)

                    WebSocketTabView(
                        client: client,
                        resetToken: resetToken
                    )
                    .tabItem {
                        Label(ShowcaseTab.websocket.label, systemImage: ShowcaseTab.websocket.systemImage)
                            .accessibilityIdentifier("nav_tab_websocket")
                    }
                    .tag(ShowcaseTab.websocket)

                    SettingsTabView(
                        themeMode: $themeMode,
                        compactMode: $compactMode,
                        lastDeepLink: lastDeepLink,
                        onResetAll: {
                            resetToken += 1
                            themeMode = .system
                            compactMode = false
                            lastDeepLink = "none"
                            deepLinkPostId = nil
                            selectedTab = .controls
                        }
                    )
                    .tabItem {
                        Label(ShowcaseTab.settings.label, systemImage: ShowcaseTab.settings.systemImage)
                            .accessibilityIdentifier("nav_tab_settings")
                    }
                    .tag(ShowcaseTab.settings)
                }
                .tint(.orange)
                .preferredColorScheme(preferredScheme)
                .onOpenURL { url in
                    handleDeepLink(url)
                }

                if let msg = snackbarMessage {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(.white)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .background(Color.black.opacity(0.85))
                        .clipShape(Capsule())
                        .padding(.bottom, 64)
                        .accessibilityIdentifier("snackbar_host")
                }
            }
        }
    }

    private var preferredScheme: ColorScheme? {
        switch themeMode {
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }

    private func handleDeepLink(_ url: URL) {
        guard url.scheme == "oxium", url.host == "showcase" else { return }
        lastDeepLink = url.absoluteString
        let segments = url.pathComponents.filter { $0 != "/" }
        let route = segments.first ?? ""
        selectedTab = ShowcaseTab(rawValue: route) ?? .controls
        deepLinkPostId = route == "netmock" && segments.count > 1 ? Int(segments[1]) : nil
    }
}

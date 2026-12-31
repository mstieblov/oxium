import SwiftUI
import UIKit
import UserNotifications

struct SettingsTabView: View {
    @Binding var themeMode: ThemeMode
    @Binding var compactMode: Bool
    let lastDeepLink: String
    let onResetAll: () -> Void

    @State private var clipboardInput = "oxium-clip-value"
    @State private var clipboardReadout = "(empty)"
    @State private var notifStatus = "UNKNOWN"

    var body: some View {
        GeometryReader { geo in
            let orientation = geo.size.width > geo.size.height ? "LANDSCAPE" : "PORTRAIT"
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Settings & Device")
                        .font(.title2.bold())
                        .accessibilityIdentifier("settings_header")
                    Text("Device environment, theme, clipboard, permissions, and deep links.")
                        .font(.caption)
                        .foregroundStyle(.secondary)

                    GroupBox("Appearance") {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 12) {
                                ForEach(ThemeMode.allCases) { mode in
                                    Button {
                                        themeMode = mode
                                    } label: {
                                        Label(
                                            mode.label,
                                            systemImage: themeMode == mode ? "largecircle.fill.circle" : "circle"
                                        )
                                        .font(.caption)
                                    }
                                    .accessibilityIdentifier("theme_radio_\(mode.rawValue)")
                                }
                            }
                            Text("Theme: \(themeMode.label)")
                                .font(.caption)
                                .accessibilityIdentifier("theme_status_label")

                            Toggle("Compact Spacing", isOn: $compactMode)
                                .accessibilityIdentifier("compact_mode_switch")
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }

                    GroupBox("Device Readout") {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Orientation: \(orientation)")
                                .accessibilityIdentifier("orientation_label")
                            Text("Font Scale: \(String(format: "%.2f", UIFontMetrics.default.scaledValue(for: 1.0)))")
                                .accessibilityIdentifier("font_scale_label")
                            Text("Locale: \(Locale.current.identifier)")
                                .accessibilityIdentifier("locale_label")
                            Text("Deep Link: \(lastDeepLink)")
                                .font(.caption)
                                .accessibilityIdentifier("deep_link_label")
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }

                    GroupBox("Clipboard") {
                        VStack(alignment: .leading, spacing: 8) {
                            TextField("Clipboard Text", text: $clipboardInput)
                                .textFieldStyle(.roundedBorder)
                                .accessibilityIdentifier("clipboard_input")
                            HStack(spacing: 8) {
                                Button("Copy") {
                                    UIPasteboard.general.string = clipboardInput
                                    clipboardReadout = "COPIED: \(clipboardInput)"
                                }
                                .buttonStyle(.borderedProminent)
                                .accessibilityIdentifier("clipboard_write_btn")

                                Button("Read") {
                                    clipboardReadout = UIPasteboard.general.string ?? "(empty)"
                                }
                                .buttonStyle(.bordered)
                                .accessibilityIdentifier("clipboard_read_btn")
                            }
                            Text(clipboardReadout)
                                .font(.caption)
                                .accessibilityIdentifier("clipboard_value_label")
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }

                    GroupBox("Permissions & State") {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text("Notifications: \(notifStatus)")
                                    .accessibilityIdentifier("notif_permission_status_label")
                                Spacer()
                                Button("Check / Request") {
                                    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound]) { granted, _ in
                                        DispatchQueue.main.async {
                                            notifStatus = granted ? "GRANTED" : "DENIED"
                                        }
                                    }
                                }
                                .buttonStyle(.borderedProminent)
                                .accessibilityIdentifier("request_notif_permission_btn")
                            }

                            Button("Reset App State") {
                                onResetAll()
                            }
                            .buttonStyle(.bordered)
                            .frame(maxWidth: .infinity)
                            .accessibilityIdentifier("reset_state_btn")
                        }
                    }
                }
                .padding()
            }
        }
        .onAppear { refreshPermissionStatus() }
    }

    private func refreshPermissionStatus() {
        UNUserNotificationCenter.current().getNotificationSettings { settings in
            DispatchQueue.main.async {
                switch settings.authorizationStatus {
                case .authorized, .provisional, .ephemeral:
                    notifStatus = "GRANTED"
                case .denied:
                    notifStatus = "DENIED"
                default:
                    notifStatus = "NOT_DETERMINED"
                }
            }
        }
    }
}

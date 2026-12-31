import SwiftUI

struct ControlsTabView: View {
    let compactMode: Bool
    let resetToken: Int
    let onShowSnackbar: (String) -> Void

    @State private var email = ""
    @State private var password = ""
    @State private var formStatus = "Ready"
    @State private var featureEnabled = false
    @State private var termsAccepted = false
    @State private var selectedTier = "free"
    @State private var priority: Double = 3
    @State private var chipAndroid = true
    @State private var chipIos = false
    @State private var chipNetmock = true
    @State private var selectedEnv = "staging"
    @State private var showDialog = false
    @State private var dialogOutcome = "none"
    @State private var showSheet = false
    @State private var sheetSelection = "none"

    private let envOptions = ["staging", "production", "local"]
    private let tiers = [("free", "Free"), ("pro", "Pro"), ("enterprise", "Ent")]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: compactMode ? 8 : 14) {
                Text("Controls & Forms")
                    .font(.title2.bold())
                    .accessibilityIdentifier("controls_header")
                Text("Native SwiftUI semantics, alerts, sheets, and scrolling.")
                    .font(.caption)
                    .foregroundStyle(.secondary)

                GroupBox("Form Validation") {
                    VStack(alignment: .leading, spacing: 10) {
                        TextField("qa@oxium.dev", text: $email)
                            .textFieldStyle(.roundedBorder)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .accessibilityIdentifier("email_input")

                        SecureField("Min 6 characters", text: $password)
                            .textFieldStyle(.roundedBorder)
                            .accessibilityIdentifier("password_input")

                        HStack {
                            Button("Validate") {
                                if !email.contains("@") {
                                    formStatus = "ERROR: Invalid email"
                                } else if password.count < 6 {
                                    formStatus = "ERROR: Password too short"
                                } else if !termsAccepted {
                                    formStatus = "ERROR: Accept terms first"
                                } else {
                                    formStatus = "VALID: \(email) (\(selectedTier)/\(selectedEnv))"
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .accessibilityIdentifier("validate_form_btn")

                            Spacer()

                            Text(formStatus)
                                .font(.caption)
                                .accessibilityIdentifier("form_status_banner")
                        }
                    }
                    .padding(.vertical, 4)
                }

                GroupBox("Toggles, Sliders & Selection") {
                    VStack(alignment: .leading, spacing: 10) {
                        Toggle("Feature Flag", isOn: $featureEnabled)
                            .accessibilityIdentifier("feature_flag_switch")

                        Toggle("Accept Terms & Conditions", isOn: $termsAccepted)
                            .accessibilityIdentifier("terms_checkbox")

                        HStack(spacing: 12) {
                            ForEach(tiers, id: \.0) { id, label in
                                Button {
                                    selectedTier = id
                                } label: {
                                    Label(
                                        label,
                                        systemImage: selectedTier == id ? "largecircle.fill.circle" : "circle"
                                    )
                                    .font(.caption)
                                }
                                .accessibilityIdentifier("tier_radio_\(id)")
                            }
                        }

                        HStack {
                            Text("Priority")
                            Spacer()
                            Text("\(Int(priority.rounded()))")
                                .fontWeight(.bold)
                                .accessibilityIdentifier("priority_value_label")
                        }
                        Slider(value: $priority, in: 1...5, step: 1)
                            .accessibilityIdentifier("priority_slider")

                        HStack(spacing: 8) {
                            chipButton("Android", selected: $chipAndroid, id: "chip_android")
                            chipButton("iOS", selected: $chipIos, id: "chip_ios")
                            chipButton("NetMock", selected: $chipNetmock, id: "chip_netmock")
                        }

                        Picker("Environment", selection: $selectedEnv) {
                            ForEach(envOptions, id: \.self) { env in
                                Text(env)
                                    .tag(env)
                                    .accessibilityIdentifier("env_dropdown_option_\(env)")
                            }
                        }
                        .pickerStyle(.menu)
                        .accessibilityIdentifier("env_dropdown_trigger")
                    }
                    .padding(.vertical, 4)
                }

                GroupBox("Overlays & Feedback") {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 8) {
                            Button("Dialog") { showDialog = true }
                                .buttonStyle(.borderedProminent)
                                .accessibilityIdentifier("open_dialog_btn")
                            Button("Sheet") { showSheet = true }
                                .buttonStyle(.bordered)
                                .accessibilityIdentifier("open_sheet_btn")
                            Button("Snack") { onShowSnackbar("Oxium snackbar fired!") }
                                .buttonStyle(.bordered)
                                .accessibilityIdentifier("show_snackbar_btn")
                        }
                        HStack {
                            Text("Dialog: \(dialogOutcome)")
                                .font(.caption)
                                .accessibilityIdentifier("dialog_result_label")
                            Spacer()
                            Text("Sheet: \(sheetSelection)")
                                .font(.caption)
                                .accessibilityIdentifier("sheet_result_label")
                        }
                    }
                    .padding(.vertical, 4)
                }

                Text("Scrollable Catalog (20 items)")
                    .font(.headline)

                LazyVStack(spacing: 8) {
                    ForEach(0..<20, id: \.self) { idx in
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Catalog Item #\(idx)").fontWeight(.medium)
                            Text("Deterministic row payload \(idx)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                        .background(Color(.secondarySystemBackground))
                        .clipShape(RoundedRectangle(cornerRadius: 8))
                        .accessibilityIdentifier("catalog_item_\(idx)")
                    }
                }
            }
            .padding()
        }
        .accessibilityIdentifier("catalog_list")
        .alert("Confirm Action", isPresented: $showDialog) {
            Button("Confirm") { dialogOutcome = "confirmed" }
                .accessibilityIdentifier("dialog_confirm_btn")
            Button("Cancel", role: .cancel) { dialogOutcome = "cancelled" }
                .accessibilityIdentifier("dialog_cancel_btn")
        } message: {
            Text("This alert exposes SwiftUI accessibility identifiers.")
        }
        .sheet(isPresented: $showSheet) {
            VStack(spacing: 14) {
                Text("Select Option").font(.title3.bold())
                Button("Alpha Channel") {
                    sheetSelection = "alpha"
                    showSheet = false
                }
                .buttonStyle(.borderedProminent)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("sheet_item_alpha")

                Button("Beta Channel") {
                    sheetSelection = "beta"
                    showSheet = false
                }
                .buttonStyle(.bordered)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("sheet_item_beta")

                Button("Close") { showSheet = false }
                    .accessibilityIdentifier("sheet_dismiss_btn")
            }
            .padding(24)
            .presentationDetents([.medium])
        }
        .onChange(of: resetToken) { _ in
            email = ""
            password = ""
            formStatus = "Ready"
            featureEnabled = false
            termsAccepted = false
            selectedTier = "free"
            priority = 3
            chipAndroid = true
            chipIos = false
            chipNetmock = true
            selectedEnv = "staging"
            showDialog = false
            dialogOutcome = "none"
            showSheet = false
            sheetSelection = "none"
        }
    }

    private func chipButton(_ label: String, selected: Binding<Bool>, id: String) -> some View {
        Button(label) {
            selected.wrappedValue.toggle()
        }
        .font(.caption)
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(selected.wrappedValue ? Color.orange.opacity(0.25) : Color(.tertiarySystemBackground))
        .clipShape(Capsule())
        .accessibilityIdentifier(id)
    }
}

# Oxium iOS Showcase

A native **SwiftUI** iOS Simulator showcase app (`dev.oxium.showcase`) mirroring the Android Compose showcase with matching `accessibilityIdentifier`s so the same Oxium POM `pytest` suite can target both platforms.

## Tabs

| Tab | What it exercises |
|---|---|
| **Controls** | Inputs, password field, form validation, `Toggle`, checkbox, segmented/radio picker, `Slider`, filter chips, menu picker, `Alert`, modal `sheet`, snackbar banner, and a 20-item `ScrollView`/`LazyVStack`. |
| **NetMock** | REST HTTPS against JSONPlaceholder & httpbin (`GET /posts?_limit=5` with detail view, `POST /posts` with `matchesJsonPath`, stateful `503 -> 503 -> 200` retry sequence, `httpbin.org` hermetic `599` blocking, and offline `503` recovery). |
| **GraphQL** | Queries (`GetCountry` with `US`/`JP` variable matching) and mutations (`BookmarkCountry`) against `countries.trevorblades.com/graphql`, plus a raw payload inspector view. |
| **WebSocket** | Live `wss://echo.websocket.org` connection with bidirectional `ORDER_UPDATE -> ACK` handling, `PING -> PONG` auto-reply, frame log, and disconnect. |
| **Settings** | Appearance (`System`/`Light`/`Dark`), compact mode, orientation/font-scale/locale readouts, clipboard copy/read (`UIPasteboard`), local notification permission status/request, deep links (`oxium://showcase/<tab>[/<id>]`), and reset. |

## Quick Start (macOS)

1. **Generate the Xcode project** (no checked-in `.pbxproj`):
   ```bash
   cd examples/ios-showcase
   brew install xcodegen
   xcodegen generate
   ```
2. **Build for iOS Simulator:**
   ```bash
   xcodebuild \
     -project OxiumShowcase.xcodeproj \
     -scheme OxiumShowcase \
     -sdk iphonesimulator \
     -destination 'platform=iOS Simulator,name=iPhone 16' \
     -derivedDataPath build \
     CODE_SIGNING_ALLOWED=NO \
     build
   ```
3. **Run the shared POM `pytest` suite:**
   ```bash
   oxium run --runner pytest -- --oxium-target ios -v ../android-showcase/tests
   ```
   *(Oxium automatically installs its Root CA via `xcrun simctl keychain <udid> add-root-cert` and injects `SIMCTL_CHILD_HTTP_PROXY`.)*

## CI Workflow

See [`.github/workflows/ios-showcase.yml`](../../.github/workflows/ios-showcase.yml) for a clean, reusable `macos-latest` workflow using XcodeGen and `xcodebuild`.

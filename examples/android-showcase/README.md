# Oxium Android Showcase

A native **Kotlin + Jetpack Compose** debug APK and **Page Object Model (POM)** Python `pytest` suite designed to showcase and stress-test Oxium end-to-end on real Android emulators.

## Tabs

| Tab | What it exercises |
|---|---|
| **Controls** | Compose text inputs, password field, form validation, `Switch`, `Checkbox`, `RadioButton`, `Slider`, `FilterChip`, `ExposedDropdownMenuBox`, `AlertDialog`, `ModalBottomSheet`, `Snackbar`, and a 20-item scrollable `LazyColumn`. |
| **NetMock** | REST HTTPS against JSONPlaceholder & httpbin (`GET /posts?_limit=5` with detail view, `POST /posts` with `matchesJsonPath`, stateful `503 -> 503 -> 200` retry sequence, `httpbin.org` hermetic `599` blocking, and `offline` condition recovery). |
| **GraphQL** | Queries (`GetCountry` with `US`/`JP` variable matching) and mutations (`BookmarkCountry`) against `countries.trevorblades.com/graphql`, plus a raw GraphQL payload inspector view. |
| **WebSocket** | Live `wss://echo.websocket.org` connection with bidirectional `ORDER_UPDATE -> ACK` banner/reply handling, `PING -> PONG` auto-reply, frame log, and clean disconnect. |
| **Settings** | Appearance (`System`/`Light`/`Dark`), compact mode toggle, orientation readout, font scale readout, locale readout, clipboard copy/read roundtrip, `POST_NOTIFICATIONS` runtime permission check/request, deep link handler (`oxium://showcase/<tab>[/<id>]`), and app state reset. |

## Project Layout

```text
examples/android-showcase/
├── oxium.toml                      # Declarative Android & hermetic NetMock config
├── app/                            # Kotlin + Jetpack Compose app (`dev.oxium.showcase`)
└── tests/
    ├── conftest.py                 # POM fixtures + autouse UI reset
    ├── mocks/mappings/             # WireMock REST + GraphQL stubs
    ├── pages/                      # Page Object Model classes
    │   ├── base_page.py
    │   ├── controls_page.py
    │   ├── netmock_page.py
    │   ├── graphql_page.py
    │   ├── websocket_page.py
    │   └── settings_page.py
    ├── test_controls.py
    ├── test_netmock_rest.py
    ├── test_graphql.py
    ├── test_websocket.py
    └── test_settings_and_device.py
```

## Quick Start (Local)

1. **Generate debug MITM TLS trust assets** from inside `examples/android-showcase/` so `.oxium-cache/ca` matches the directory where `oxium run` executes:
   ```bash
   cd examples/android-showcase
   oxium android-netsec --res-dir app/src/debug/res
   ```
2. **Validate WireMock stubs:**
   ```bash
   oxium mock-verify --dir tests/mocks
   ```
3. **Build the debug APK:**
   ```bash
   gradle assembleDebug
   ```
4. **Boot an Android emulator** (e.g. `emulator -avd oxium_api34`) and run the suite:
   ```bash
   oxium run --runner pytest -- --oxium-target android -v
   ```
5. **Inspect reports:**
   ```bash
   oxium report --dir reports
   ```

## Compose Semantics Note

Every root layout, `AlertDialog`, `ModalBottomSheet`, and `ExposedDropdownMenu` sets:

```kotlin
Modifier.semantics { testTagsAsResourceId = true }
```

This ensures Jetpack Compose `testTag` values are exposed as Android `viewIdResourceName` entries inside Oxium's binary `FlatUiNode` arena so `app.id("...")` works deterministically even inside overlay windows.

import type { APIRoute } from 'astro';

export const GET: APIRoute = ({ site }) => {
  const base = import.meta.env.BASE_URL.replace(/\/$/, '');
  const origin = site ? site.toString().replace(/\/$/, '') : 'https://mstieblov.github.io';
  const root = `${origin}${base}`;

  const body = `# oxium

> Open-source mobile UI and network automation engine written in Rust, targeting Android, Wear OS, Android TV, iOS, and React Native apps, with Python (pytest), TypeScript (Vitest), Java/Kotlin (JVM), and built-in MCP server support.

oxium replaces slow WebDriver XML dumps with a 48-byte FlatUiNode binary arena and runs element lookup, 3-frame XXH3 quiescence checks, and tap/type actions in a single on-device roundtrip. Every parallel worker gets its own isolated Rust HTTPS/HTTP2 proxy (oxium-netmock) for static JSON mocks, retry sequences, GraphQL matching, WebSocket stubs, and gRPC / gRPC-Web mocking. Passing tests write nothing to disk; failures flush screenshots, Perfetto traces, redacted HAR 1.2, and UI dumps.

## Getting Started

- [Installation](${root}/getting-started/installation/): Install oxium for Python, TypeScript, or JVM (Java & Kotlin), configure oxium.toml, and run oxium doctor.
- [Platforms](${root}/platforms/): Supported Android, Wear OS, Android TV, iOS, React Native, and Virtual Loopback targets and transport details.
- [Writing Tests](${root}/getting-started/writing-tests/): Write cross-platform UI and NetMock tests with locators, atomic actions, and expect().
- [Running Tests](${root}/getting-started/running-tests/): Run specs on virtual, Android, or iOS targets and inspect reports.

## Agentic & MCP

- [MCP Overview & Setup](${root}/agentic-mcp/): Connect Claude Code, Cursor, Antigravity, or other MCP clients to \`oxium mcp\` over stdio.
- [MCP Tools & Resources](${root}/mcp/tools-and-resources/): Full parameter reference for all 17 MCP tools (13 core, 7 read-only) and 3 live resources.
- [MCP Workflows & Recipes](${root}/mcp/workflows/): Step-by-step patterns for authoring specs, testing retry sequences, self-healing selectors, and Wear OS/TV.
- [Token Efficiency & Batching](${root}/mcp/token-efficiency/): Batch actions, incremental UI diffs, bounded network inspection, and \`--profile core\`.
- [Multi-MCP & Hardening](${root}/mcp/security-and-multi-mcp/): Pair oxium safely with Figma, Sentry, or GitHub MCP using \`--workspace-root\`, \`--read-only\`, and automatic body secret redaction.

## Core Guides

- [Locators](${root}/guides/locators/): Selector priority and how React Native, Compose, XML Views, SwiftUI, and UIKit map to FlatUiNode.
- [Actions & UI Quiescence](${root}/guides/actions-and-quiescence/): Atomic on-device actions, 3-frame XXH3 stability checks, virtualized list scrolling, and deep links.
- [Assertions (expect)](${root}/guides/assertions/): Auto-retrying UI and NetMock assertions backed by Rust polling.
- [Network & oxium NetMock](${root}/guides/network-and-wiremock/): Proxy modes, static JSON mappings, stateful 503 to 200 retry sequences, quiescence, and CA trust.
- [WebSocket Mocking](${root}/guides/network-websockets/): Interactive ws:// and wss:// mock channels, server frame pushes, auto-replies, and frame capture.
- [gRPC & gRPC-Web Mocking](${root}/guides/network-grpc/): Native HTTP/2 (h2/h2c), gRPC-Web, gRPC-Web-Text, request.grpc / response.grpc schemas, trailers, and safety limits.
- [GraphQL Mocking](${root}/guides/network-graphql/): Spec-aware request.graphql matching, aliases, batching, GET/POST, and matchesJsonPath.
- [NetMock Mapping Reference](${root}/guides/wiremock-matching-reference/): Complete JSON matcher and response schema for tests/mocks/mappings/*.json.
- [Page Object Model](${root}/guides/page-object-model/): Organizing larger mobile suites with typed Page Objects.
- [Test Structure & Isolation](${root}/guides/test-structure-and-isolation/): Per-test fixture scoping and stub isolation across parallel workers.
- [Best Practices](${root}/guides/best-practices/): Practical patterns for fast, low-flake mobile test suites.
- [Causal Recorder & Codegen](${root}/guides/causal-recorder-and-codegen/): Record real device flows and generate pytest or Vitest specs with sanitized stubs.
- [Migrating from Appium & Detox](${root}/guides/migrating-from-appium-and-detox/): Mapping selectors, waits, and mocks from Appium or Detox to oxium.

## Device Controls & Scenarios

- [Overview & Support Matrix](${root}/guides/device-controls-and-scenarios/): Android, Wear OS, Android TV, and iOS capability matrix.
- [Permissions Handling](${root}/device-controls/permissions/): Granting, revoking, and resetting runtime permissions.
- [Files & Media Upload](${root}/device-controls/files-and-media/): Pushing photos, documents, and media into test devices.
- [Orientation, Lifecycle & Metadata](${root}/device-controls/orientation-and-lifecycle/): Screen rotation, background/foreground transitions, and app info.
- [Network Conditions & Throttling](${root}/device-controls/network-conditions/): Offline mode, latency, and bandwidth shaping.
- [Appearance, Locale & Geolocation](${root}/device-controls/environment/): Dark mode, system locale, timezone, and GPS overrides.
- [Hardware, Power & Biometrics](${root}/device-controls/hardware-and-biometrics/): Battery state, Face ID / Touch ID / fingerprint prompts, and device keys.
- [Queries, Gestures, Clipboard & Visual Diff](${root}/device-controls/queries-and-gestures/): Element queries, custom gestures, clipboard access, and screenshot comparisons.
- [WebView & Hybrid Contexts](${root}/device-controls/webview/): Working with embedded WebViews alongside native UI.

## API Reference

- [AppDriver](${root}/api/app-driver/): Device lifecycle, locators, screenshots, deep links, and system actions.
- [ElementLocator](${root}/api/element-locator/): Selector actions, gestures, scrolling, and state queries.
- [NetworkController & NetMock](${root}/api/network-controller/): Dynamic stubs, retry sequences, GraphQL & gRPC matching, WebSocket channels, and traffic inspection.
- [Assertions (expect)](${root}/api/assertions/): Full list of UI and network matchers.
- [Sessions, connect() & Fixtures](${root}/api/session-and-fixtures/): Pytest fixtures, TypeScript connect() / runTracedTest(), and JVM Oxium.connect() / oxiumSession setup.

## CI & Architecture

- [GitHub Actions CI](${root}/ci/github-actions/): Ready-to-use workflows for Android, iOS, and Docker / GHCR container CI runs.
- [Parallelism & Sharding](${root}/ci/parallelism-and-sharding/): Running isolated device workers side by side.
- [CI Advisors & Troubleshooting](${root}/ci/advisors-and-troubleshooting/): Diagnosing hermetic 599 errors, TLS trust, and flaky steps.
- [System Overview](${root}/overview/): Core design invariants, framework mapping, and live platform verification notes.
- [Configuration & CLI](${root}/configuration-and-cli/): Full oxium.toml reference, CLI commands, and building from source.
- [Flight Recorder & Traces](${root}/reporting-and-traces/): Ring-buffer video, Perfetto traces, redacted HAR 1.2, and HTML scrubber.
- [Crates & Wire Protocol](${root}/modules-and-protocol/): Rust workspace layout and OX/OXUI binary protocol details.

## SDK Quickstarts

- [Python Getting Started](${root}/python/getting-started/)
- [Python Specs & NetMock](${root}/python/specs-and-wiremock/)
- [Node.js Getting Started](${root}/node/getting-started/)
- [Node.js Specs & NetMock](${root}/node/specs-and-wiremock/)
- [JVM (Java & Kotlin) Getting Started](${root}/jvm/getting-started/)
- [JVM Specs & NetMock](${root}/jvm/specs-and-wiremock/)

## Optional

- [Changelog](${root}/changelog/): Release history and notable changes.
- [GitHub Repository](https://github.com/mstieblov/oxium)
- [crates.io (oxium-sdk)](https://crates.io/crates/oxium-sdk)
- [PyPI (oxium)](https://pypi.org/project/oxium/)
- [npm (oxium)](https://www.npmjs.com/package/oxium)
- [Maven Central (io.github.mstieblov:oxium)](https://central.sonatype.com/artifact/io.github.mstieblov/oxium)
- [GHCR (ghcr.io/mstieblov/oxium)](https://github.com/mstieblov/oxium/pkgs/container/oxium)
`;

  return new Response(body, {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};

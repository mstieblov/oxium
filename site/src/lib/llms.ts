import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join, posix, relative, resolve } from 'node:path';

function findRepoRoot(): string {
  const candidates = [resolve(process.cwd(), '..'), process.cwd()];
  for (const dir of candidates) {
    if (existsSync(join(dir, 'docs')) && existsSync(join(dir, 'CHANGELOG.md'))) {
      return dir;
    }
  }
  return resolve(process.cwd(), '..');
}

const REPO_ROOT = findRepoRoot();
export const DOCS_DIR = join(REPO_ROOT, 'docs');
export const CHANGELOG_PATH = join(REPO_ROOT, 'CHANGELOG.md');
export const VERSION_PATH = join(REPO_ROOT, 'VERSION');

export interface LlmsDocItem {
  slug: string;
  title: string;
  summary: string;
}

export interface LlmsSection {
  heading: string;
  items: LlmsDocItem[];
}

export const LLMS_SECTIONS: LlmsSection[] = [
  {
    heading: 'Getting Started',
    items: [
      {
        slug: 'getting-started/installation',
        title: 'Installation',
        summary: 'Install oxium (Python/PyPI, TypeScript/npm, JVM/Maven Central, CLI/crates.io/GHCR), configure oxium.toml, run oxium doctor.',
      },
      {
        slug: 'platforms',
        title: 'Platforms',
        summary: 'Android (API 28+), Wear OS, Android TV, Android Automotive OS (AAOS), iOS (16+), React Native (Paper/Fabric), Virtual Loopback.',
      },
      {
        slug: 'getting-started/writing-tests',
        title: 'Writing Tests',
        summary: 'Cross-platform locators, atomic quiescence-gated actions, NetMock stubs, expect() assertions.',
      },
      {
        slug: 'getting-started/running-tests',
        title: 'Running Tests',
        summary: 'Run specs on virtual, Android (per-device localabstract socket), or iOS targets; inspect reports.',
      },
    ],
  },
  {
    heading: 'Agentic & MCP',
    items: [
      {
        slug: 'agentic-mcp',
        title: 'MCP Overview & Setup',
        summary: 'oxium mcp JSON-RPC 2.0 stdio server config for Claude Code, Cursor, Antigravity, VS Code.',
      },
      {
        slug: 'mcp/tools-and-resources',
        title: 'MCP Tools & Resources',
        summary: 'Parameter schema for all 21 MCP tools (13 --profile core, 9 --read-only) and 3 read-only resources.',
      },
      {
        slug: 'mcp/workflows',
        title: 'MCP Workflows & Recipes',
        summary: 'Recipes for spec authoring, 503->200 retry sequences, WebSocket/gRPC mocking, selector self-healing, Wear OS/TV.',
      },
      {
        slug: 'mcp/token-efficiency',
        title: 'Token Efficiency & Batching',
        summary: 'oxium_act_batch, since_hash/diff UI capture, bounded network inspection, --profile core.',
      },
      {
        slug: 'mcp/security-and-multi-mcp',
        title: 'Multi-MCP & Hardening',
        summary: '--workspace-root sandboxing, --read-only mode, secret redaction, frame/body/gesture bounds, Android/iOS path safety.',
      },
    ],
  },
  {
    heading: 'Core Guides',
    items: [
      {
        slug: 'guides/locators',
        title: 'Locators',
        summary: 'Selector priority and React Native/Compose/XML Views/SwiftUI/UIKit mapping to FlatUiNode.',
      },
      {
        slug: 'guides/actions-and-quiescence',
        title: 'Actions & UI Quiescence',
        summary: 'Atomic on-device actions, 3-frame XXH3 + optional Tier 2 luma settle, scrolling, deep links.',
      },
      {
        slug: 'guides/assertions',
        title: 'Assertions (expect)',
        summary: 'Auto-retrying UI and NetMock assertions backed by Rust polling.',
      },
      {
        slug: 'guides/network-and-wiremock',
        title: 'Network & NetMock',
        summary: 'passthrough/hybrid/hermetic modes, static JSON mappings, stateful retry sequences, quiescence, CA trust.',
      },
      {
        slug: 'guides/network-websockets',
        title: 'WebSocket Mocking',
        summary: 'ws:// and wss:// mock channels, server push (text/JSON/binary), auto-replies, frame capture.',
      },
      {
        slug: 'guides/network-grpc',
        title: 'gRPC & gRPC-Web Mocking',
        summary: 'HTTP/2 (h2/h2c), gRPC-Web, gRPC-Web-Text, request.grpc/response.grpc schemas, trailers, safety limits.',
      },
      {
        slug: 'guides/network-graphql',
        title: 'GraphQL Mocking',
        summary: 'request.graphql matching, aliases, batching, GET/POST, matchesJsonPath.',
      },
      {
        slug: 'guides/wiremock-matching-reference',
        title: 'NetMock Mapping Reference',
        summary: 'Complete JSON matcher and response schema for tests/mocks/mappings/*.json.',
      },
      {
        slug: 'guides/page-object-model',
        title: 'Page Object Model',
        summary: 'Structuring mobile suites with typed Page Objects.',
      },
      {
        slug: 'guides/test-structure-and-isolation',
        title: 'Test Structure & Isolation',
        summary: 'Per-test fixture scoping and per-device stub isolation across parallel workers.',
      },
      {
        slug: 'guides/best-practices',
        title: 'Best Practices',
        summary: 'Deterministic, low-flake mobile test suite patterns.',
      },
      {
        slug: 'guides/causal-recorder-and-codegen',
        title: 'Causal Recorder & Codegen',
        summary: 'Record device touches + network traffic into pytest/Vitest specs and sanitized stubs.',
      },
      {
        slug: 'guides/migrating-from-appium-and-detox',
        title: 'Migrating from Appium & Detox',
        summary: 'Selector, wait, and mock migration map from Appium/Detox to oxium.',
      },
    ],
  },
  {
    heading: 'Device Controls & Scenarios',
    items: [
      {
        slug: 'guides/device-controls-and-scenarios',
        title: 'Overview & Support Matrix',
        summary: 'Android, Wear OS, Android TV, and iOS device control capability matrix.',
      },
      {
        slug: 'device-controls/permissions',
        title: 'Permissions Handling',
        summary: 'Grant, revoke, and reset runtime permissions (incl. multi-user).',
      },
      {
        slug: 'device-controls/files-and-media',
        title: 'Files & Media Upload',
        summary: 'Push/pull files and media into test devices (shell-quoted on Android, container-sandboxed on iOS).',
      },
      {
        slug: 'device-controls/orientation-and-lifecycle',
        title: 'Orientation, Lifecycle & Metadata',
        summary: 'Rotation, background/foreground, launch_args, app state, device metadata.',
      },
      {
        slug: 'device-controls/network-conditions',
        title: 'Network Conditions & Throttling',
        summary: 'Offline, latency, bandwidth, packet loss presets (normal/offline/edge/slow_3g/fast_3g/lossy).',
      },
      {
        slug: 'device-controls/environment',
        title: 'Appearance, Locale & Geolocation',
        summary: 'Dark mode, font scale, locale, timezone, GPS overrides.',
      },
      {
        slug: 'device-controls/hardware-and-biometrics',
        title: 'Hardware, Power & Biometrics',
        summary: 'Battery simulation, Face ID/Touch ID/fingerprint prompts, hardware keys, rotary scroll.',
      },
      {
        slug: 'device-controls/queries-and-gestures',
        title: 'Queries, Gestures, Clipboard & Visual Diff',
        summary: 'Element queries, multi-touch/stylus/drag gestures, clipboard RPCs, byte-level screenshot diff.',
      },
      {
        slug: 'device-controls/android-automotive',
        title: 'Android Automotive OS (AAOS)',
        summary: 'Multi-display display_id capture and input routing, car_service driving states, rotary controller, DO activity checks, Kotlin onDisplay DSL.',
      },
      {
        slug: 'device-controls/webview',
        title: 'WebView & Hybrid Contexts',
        summary: 'Inspect and automate embedded WebViews alongside native UI.',
      },
    ],
  },
  {
    heading: 'API Reference',
    items: [
      {
        slug: 'api/app-driver',
        title: 'AppDriver',
        summary: 'Lifecycle, locators, screenshots, deep links, device controls, system actions.',
      },
      {
        slug: 'api/element-locator',
        title: 'ElementLocator',
        summary: 'Selector actions, gestures, scrolling, state queries.',
      },
      {
        slug: 'api/network-controller',
        title: 'NetworkController & NetMock',
        summary: 'Dynamic stubs, retry sequences, GraphQL/gRPC matchers, WebSocket channels, traffic inspection.',
      },
      {
        slug: 'api/assertions',
        title: 'Assertions (expect)',
        summary: 'Complete UI and network assertion matcher reference.',
      },
      {
        slug: 'api/session-and-fixtures',
        title: 'Sessions, connect() & Fixtures',
        summary: 'pytest fixtures, TypeScript connect()/runTracedTest(), JVM Oxium.connect()/oxiumSession.',
      },
    ],
  },
  {
    heading: 'CI & Architecture',
    items: [
      {
        slug: 'ci/github-actions',
        title: 'GitHub Actions CI',
        summary: 'Workflows for Android, iOS, and Docker/GHCR container CI runs.',
      },
      {
        slug: 'ci/parallelism-and-sharding',
        title: 'Parallelism & Sharding',
        summary: 'Isolated device leases and parallel workers (pytest-xdist, Vitest, Gradle).',
      },
      {
        slug: 'ci/advisors-and-troubleshooting',
        title: 'CI Advisors & Troubleshooting',
        summary: 'Diagnosing hermetic 599 errors, TLS CA trust, stale daemons, flaky steps.',
      },
      {
        slug: 'overview',
        title: 'System Overview',
        summary: 'Design invariants, FlatUiNode framework mapping, platform matrix, live verification notes.',
      },
      {
        slug: 'configuration-and-cli',
        title: 'Configuration & CLI',
        summary: 'Complete oxium.toml schema, quiescence/network modes, CLI subcommands (incl. gradle & mcp), source build.',
      },
      {
        slug: 'reporting-and-traces',
        title: 'Flight Recorder & Traces',
        summary: 'Ring-buffer video, Perfetto traces, redacted HAR 1.2, HTML scrubber, JUnit XML.',
      },
      {
        slug: 'modules-and-protocol',
        title: 'Crates & Wire Protocol',
        summary: '13 Rust crates, native Android/iOS micro-daemons, 16-byte OX frame header, 48-byte FlatUiNode layout.',
      },
    ],
  },
  {
    heading: 'SDK Quickstarts',
    items: [
      { slug: 'python/getting-started', title: 'Python Getting Started', summary: 'PyO3 + pytest setup and first test.' },
      { slug: 'python/specs-and-wiremock', title: 'Python Specs & NetMock', summary: 'Python spec patterns and NetMock stubs.' },
      { slug: 'node/getting-started', title: 'Node.js Getting Started', summary: 'napi-rs + Vitest setup and first test.' },
      { slug: 'node/specs-and-wiremock', title: 'Node.js Specs & NetMock', summary: 'TypeScript spec patterns and NetMock stubs.' },
      { slug: 'jvm/getting-started', title: 'JVM (Java & Kotlin) Getting Started', summary: 'JNI + Java 17/Kotlin Coroutines setup.' },
      { slug: 'jvm/specs-and-wiremock', title: 'JVM Specs & NetMock', summary: 'Java/Kotlin spec patterns and SequenceBuilder.' },
    ],
  },
];

export function getVersion(): string {
  try {
    return readFileSync(VERSION_PATH, 'utf-8').trim() || '1.4.0';
  } catch {
    return '1.4.0';
  }
}

export function getAllDocSlugs(): string[] {
  const results: string[] = [];

  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const fullPath = join(dir, entry.name);
      const rel = relative(DOCS_DIR, fullPath).split('\\').join('/');
      if (entry.isDirectory()) {
        if (rel === 'superpowers' || rel.startsWith('superpowers/')) continue;
        walk(fullPath);
      } else if (/\.(md|mdx)$/i.test(entry.name)) {
        if (rel === 'publishing-and-registries.md') continue;
        results.push(rel.replace(/\.(md|mdx)$/i, ''));
      }
    }
  };

  walk(DOCS_DIR);
  return results.sort();
}

function readDocSource(slug: string): string {
  const mdxPath = join(DOCS_DIR, `${slug}.mdx`);
  const mdPath = join(DOCS_DIR, `${slug}.md`);
  if (existsSync(mdxPath)) return readFileSync(mdxPath, 'utf-8');
  if (existsSync(mdPath)) return readFileSync(mdPath, 'utf-8');
  throw new Error(`Doc source not found for slug: ${slug}`);
}

function parseFrontmatter(raw: string): { title?: string; description?: string; body: string } {
  const normalized = raw.replace(/\r\n/g, '\n');
  if (!normalized.startsWith('---\n')) {
    return { body: normalized };
  }
  const endIdx = normalized.indexOf('\n---\n', 4);
  if (endIdx === -1) {
    return { body: normalized };
  }
  const fm = normalized.slice(4, endIdx);
  const body = normalized.slice(endIdx + 5);

  const extractField = (key: string): string | undefined => {
    const match = fm.match(new RegExp(`^${key}:\\s*(.+)$`, 'm'));
    if (!match) return undefined;
    return match[1].trim().replace(/^["']|["']$/g, '');
  };

  return {
    title: extractField('title'),
    description: extractField('description'),
    body,
  };
}

function rewriteInternalLink(href: string, slug: string, root: string): string {
  if (/^(https?:|mailto:|#)/i.test(href)) return href;

  const hashIdx = href.indexOf('#');
  const hash = hashIdx >= 0 ? href.slice(hashIdx) : '';
  const pathPart = (hashIdx >= 0 ? href.slice(0, hashIdx) : href).trim();
  if (!pathPart) return href;

  if (pathPart.endsWith('.md') || pathPart.endsWith('.txt') || pathPart.endsWith('.xml') || pathPart.endsWith('.json')) {
    return href;
  }

  let resolved: string;
  if (pathPart.startsWith('/')) {
    resolved = pathPart.slice(1);
  } else {
    const currentDir = posix.dirname(slug);
    resolved = posix.normalize(posix.join(currentDir === '.' ? '' : currentDir, pathPart));
  }

  resolved = resolved.replace(/^\.\//, '').replace(/\/+$/, '');
  if (!resolved) return `${root}/llms.txt`;

  return `${root}/${resolved}.md${hash}`;
}

export function renderDocMarkdown(slug: string, root: string): string {
  const raw = readDocSource(slug);
  const { title, description, body } = parseFrontmatter(raw);
  const lines = body.split('\n');
  const out: string[] = [];

  let inFence = false;
  let fenceMarker = '';
  let inAdmonition = false;

  for (const line of lines) {
    const trimmed = line.trim();

    const fenceMatch = trimmed.match(/^(`{3,}|~{3,})/);
    if (fenceMatch) {
      const marker = fenceMatch[1][0];
      if (!inFence) {
        inFence = true;
        fenceMarker = marker;
      } else if (marker === fenceMarker && trimmed.replace(new RegExp(`^\\${marker}+`), '').trim() === '') {
        inFence = false;
        fenceMarker = '';
      }
      out.push(line);
      continue;
    }

    if (inFence) {
      out.push(line);
      continue;
    }

    // Strip MDX/Starlight imports outside code fences
    if (/^import\s+.*from\s+['"]@astrojs\/starlight/.test(trimmed)) {
      continue;
    }

    // Strip <Tabs ...> and </Tabs>
    if (/^<\/?Tabs(?:\s+[^>]*)?>\s*$/.test(trimmed)) {
      continue;
    }

    // Convert <TabItem label="..."> to compact markdown heading
    const tabOpenMatch = trimmed.match(/^<TabItem\s+[^>]*label=["']([^"']+)["'][^>]*>\s*$/);
    if (tabOpenMatch) {
      out.push(`#### ${tabOpenMatch[1]}`);
      out.push('');
      continue;
    }
    if (/^<\/TabItem>\s*$/.test(trimmed)) {
      out.push('');
      continue;
    }

    // Convert Starlight admonitions (:::note[Title] ... :::) to blockquotes
    const admOpenMatch = trimmed.match(/^:::(note|tip|caution|danger|warning)(?:\[([^\]]*)\])?\s*$/i);
    if (admOpenMatch) {
      inAdmonition = true;
      const kind = admOpenMatch[1].toUpperCase();
      const label = admOpenMatch[2]?.trim();
      out.push(label ? `> **${kind} (${label}):**` : `> **${kind}:**`);
      continue;
    }
    if (inAdmonition && trimmed === ':::') {
      inAdmonition = false;
      out.push('');
      continue;
    }

    const processed = line.replace(/\]\(([^)\s]+)\)/g, (full, href: string) => {
      const rewritten = rewriteInternalLink(href, slug, root);
      return rewritten === href ? full : `](${rewritten})`;
    });

    if (inAdmonition) {
      out.push(processed.trim() ? `> ${processed}` : '>');
    } else {
      out.push(processed);
    }
  }

  let cleaned = out.join('\n').replace(/\n{3,}/g, '\n\n').trim();

  // Prepend structured machine-readable header unless body already starts with the same H1
  const headerParts: string[] = [];
  const firstHeadingMatch = cleaned.match(/^#\s+(.+)$/m);
  const startsWithH1 = cleaned.startsWith('# ');

  if (title && (!startsWithH1 || (firstHeadingMatch && firstHeadingMatch[1].trim() !== title.trim()))) {
    headerParts.push(`# ${title}`);
  }
  if (description) {
    headerParts.push(`> ${description}`);
  }
  headerParts.push(`source: ${root}/${slug}/`);

  if (headerParts.length > 0) {
    cleaned = `${headerParts.join('\n\n')}\n\n${cleaned}`;
  }

  return `${cleaned}\n`;
}

export function renderChangelogMarkdown(root: string): string {
  const raw = readFileSync(CHANGELOG_PATH, 'utf-8').replace(/\r\n/g, '\n').trim();
  return `source: ${root}/changelog/\n\n${raw}\n`;
}

export function getRootUrl(site: URL | undefined): string {
  const base = import.meta.env.BASE_URL.replace(/\/$/, '');
  const origin = site ? site.toString().replace(/\/$/, '') : 'https://oxium.net';
  return `${origin}${base}`;
}

import type { APIRoute } from 'astro';
import { getRootUrl, getVersion, LLMS_SECTIONS } from '../lib/llms';

export const GET: APIRoute = ({ site }) => {
  const root = getRootUrl(site);
  const version = getVersion();

  const sectionBlocks = LLMS_SECTIONS.map((section) => {
    const lines = section.items.map(
      (item) => `- [${item.title}](${root}/${item.slug}.md): ${item.summary}`,
    );
    return `## ${section.heading}\n\n${lines.join('\n')}`;
  }).join('\n\n');

  const body = `# oxium

> v${version} — Deterministic mobile UI & network automation engine written in Rust (13 crates). Targets: Android (API 28+), Wear OS, Android TV, iOS (16+), React Native (Paper/Fabric), Virtual Loopback. SDKs: Python (pytest), TypeScript (Vitest), Java/Kotlin (JVM). Built-in MCP server: 21 tools (13 --profile core, 9 --read-only), 3 resources.

Wire protocol: 16-byte OX frame header, 48-byte FlatUiNode arena, LZ4 compression >=512B (16 MiB cap), 3-frame XXH3 + optional Tier 2 luma quiescence. Network engine (oxium-netmock): isolated per-worker MITM HTTP/HTTPS/HTTP2 proxy supporting static JSON stubs, retry sequences, GraphQL, WebSocket, and gRPC/gRPC-Web. Reporting: zero disk writes on pass; failure flushes PNG screenshots, Perfetto traces, redacted HAR 1.2, UI dumps.

All links below serve stripped, agent-optimized Markdown (.md) without HTML/JSX/UI chrome.

## Full Corpus

- [llms-full.txt](${root}/llms-full.txt): Single-file concatenation of every .md resource plus CHANGELOG.md.

${sectionBlocks}

## Optional

- [Changelog](${root}/changelog.md): Release history and notable changes.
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

import type { APIRoute } from 'astro';
import {
  getAllDocSlugs,
  getRootUrl,
  getVersion,
  LLMS_SECTIONS,
  renderChangelogMarkdown,
  renderDocMarkdown,
} from '../lib/llms';

export const GET: APIRoute = ({ site }) => {
  const root = getRootUrl(site);
  const version = getVersion();

  const seen = new Set<string>();
  const orderedSlugs: string[] = [];

  for (const section of LLMS_SECTIONS) {
    for (const item of section.items) {
      if (!seen.has(item.slug)) {
        seen.add(item.slug);
        orderedSlugs.push(item.slug);
      }
    }
  }

  for (const slug of getAllDocSlugs()) {
    if (!seen.has(slug)) {
      seen.add(slug);
      orderedSlugs.push(slug);
    }
  }

  const parts: string[] = [
    `# oxium v${version} — Full Documentation (LLM/Agent Corpus)\n\n> Deterministic mobile UI & network automation engine in Rust (13 crates). Targets: Android (API 28+), Wear OS, Android TV, iOS (16+), React Native (Paper/Fabric), Virtual Loopback. SDKs: Python (pytest), TypeScript (Vitest), Java/Kotlin (JVM). MCP: 21 tools (13 core, 9 read-only), 3 resources.\n\nindex: ${root}/llms.txt\n`,
  ];

  for (const slug of orderedSlugs) {
    parts.push(`<!-- source: ${root}/${slug}.md -->\n\n${renderDocMarkdown(slug, root).trim()}`);
  }

  parts.push(`<!-- source: ${root}/changelog.md -->\n\n${renderChangelogMarkdown(root).trim()}`);

  const body = `${parts.join('\n\n---\n\n')}\n`;

  return new Response(body, {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};

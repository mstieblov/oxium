import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

export interface ChangelogItem {
  text: string;
  children: string[];
}

export interface ChangelogSection {
  heading: string;
  items: ChangelogItem[];
}

export interface ChangelogRelease {
  version: string;
  tag: string;
  slug: string;
  date: string;
  githubUrl: string;
  isLatest: boolean;
  summary: string;
  sections: ChangelogSection[];
}

const GITHUB_RELEASES_BASE = 'https://github.com/mstieblov/oxium/releases/tag';

function stripMarkdown(input: string): string {
  return input
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/`([^`]+)`/g, '$1')
    .trim();
}

export function renderInlineMarkdown(input: string): string {
  const escaped = input
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');

  return escaped
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(
      /\[([^\]]+)\]\((https?:\/\/[^\s"'<>)]+)\)/g,
      '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>',
    );
}

export function parseChangelog(changelogPath?: string): ChangelogRelease[] {
  const resolvedPath =
    changelogPath ?? resolve(process.cwd(), '../CHANGELOG.md');
  const raw = readFileSync(resolvedPath, 'utf-8');
  const lines = raw.split(/\r?\n/);

  const releases: ChangelogRelease[] = [];
  let currentRelease: ChangelogRelease | null = null;
  let currentSection: ChangelogSection | null = null;
  let currentItem: ChangelogItem | null = null;

  for (const line of lines) {
    const relMatch = line.match(/^## \[([^\]]+)\]\s*-\s*(\d{4}-\d{2}-\d{2})\s*$/);
    if (relMatch) {
      const version = relMatch[1].trim();
      const date = relMatch[2].trim();
      const tag = version.startsWith('v') ? version : `v${version}`;
      currentRelease = {
        version,
        tag,
        slug: tag,
        date,
        githubUrl: `${GITHUB_RELEASES_BASE}/${tag}`,
        isLatest: releases.length === 0,
        summary: '',
        sections: [],
      };
      releases.push(currentRelease);
      currentSection = null;
      currentItem = null;
      continue;
    }

    if (!currentRelease) continue;

    const secMatch = line.match(/^###\s+(.+?)\s*$/);
    if (secMatch) {
      currentSection = { heading: secMatch[1].trim(), items: [] };
      currentRelease.sections.push(currentSection);
      currentItem = null;
      continue;
    }

    const topBullet = line.match(/^- (.+)$/);
    if (topBullet && currentSection) {
      currentItem = { text: topBullet[1].trim(), children: [] };
      currentSection.items.push(currentItem);
      continue;
    }

    const subBullet = line.match(/^  - (.+)$/);
    if (subBullet && currentItem) {
      currentItem.children.push(subBullet[1].trim());
    }
  }

  for (const rel of releases) {
    const firstItem = rel.sections[0]?.items[0];
    if (firstItem) {
      const candidate = firstItem.children[0] ?? firstItem.text;
      const plain = stripMarkdown(candidate);
      rel.summary = plain.length > 150 ? `${plain.slice(0, 147)}...` : plain;
    }
  }

  return releases;
}

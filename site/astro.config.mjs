import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

const require = createRequire(import.meta.url);
const starlightComponentsEntry = require.resolve('@astrojs/starlight/components');
const __dirname = dirname(fileURLToPath(import.meta.url));
const changelogRaw = readFileSync(resolve(__dirname, '../CHANGELOG.md'), 'utf-8');
const changelogEntries = [...changelogRaw.matchAll(/^## \[([^\]]+)\]\s*-\s*\d{4}-\d{2}-\d{2}\s*$/gm)].map(
  (m, idx) => {
    const version = m[1].trim();
    const tag = version.startsWith('v') ? version : `v${version}`;
    const seriesMatch = tag.match(/^(v\d+\.\d+)\.\d+/);
    return {
      label: tag,
      link: `/changelog/${tag}/`,
      series: seriesMatch ? `${seriesMatch[1]}.x` : 'Other',
      ...(idx === 0 ? { badge: { text: 'Latest', variant: 'tip' } } : {}),
    };
  },
);

const latestChangelog = changelogEntries.slice(0, 1).map(({ label, link, badge }) => ({
  label,
  link,
  ...(badge ? { badge } : {}),
}));

const olderBySeries = new Map();
for (const entry of changelogEntries.slice(1)) {
  const bucket = olderBySeries.get(entry.series) ?? [];
  bucket.push({ label: entry.label, link: entry.link });
  olderBySeries.set(entry.series, bucket);
}

const olderChangelogItems = [...olderBySeries.entries()].map(([series, items]) =>
  items.length > 1
    ? {
        label: series,
        collapsed: true,
        items,
      }
    : items[0],
);

const vercelHost =
  process.env.VERCEL_ENV === 'production'
    ? (process.env.VERCEL_PROJECT_PRODUCTION_URL ?? 'oxium.net')
    : process.env.VERCEL_URL;
const siteUrl =
  process.env.ASTRO_SITE ?? (vercelHost ? `https://${vercelHost}` : 'https://oxium.net');
const basePath = process.env.ASTRO_BASE ?? '/';
const normalizedBase = basePath === '/' ? '' : basePath.replace(/\/$/, '');
const ogImageUrl = `${siteUrl.replace(/\/$/, '')}${normalizedBase}/og-banner.png`;
const canonicalOrigin = `${siteUrl.replace(/\/$/, '')}${normalizedBase}`;
const isPreview = process.env.VERCEL_ENV === 'preview';
const latestVersion = changelogEntries[0]?.label.replace(/^v/, '') ?? '1.0.0';
const rawGaId = process.env.PUBLIC_GA_MEASUREMENT_ID?.trim() ?? '';
const gaMeasurementId =
  /^G-[A-Z0-9]+$/i.test(rawGaId) && (process.env.VERCEL_ENV === 'production' || process.env.ASTRO_ENABLE_GA === '1')
    ? rawGaId
    : '';
const googleSiteVerification = process.env.GOOGLE_SITE_VERIFICATION?.trim() ?? '';

export default defineConfig({
  site: siteUrl,
  base: basePath,
  trailingSlash: 'always',
  vite: {
    resolve: {
      alias: [
        {
          find: /^@astrojs\/starlight\/components$/,
          replacement: starlightComponentsEntry,
        },
      ],
    },
    server: {
      fs: {
        allow: ['..'],
      },
    },
  },
  integrations: [
    starlight({
      title: 'oxium',
      description:
        'Fast, reliable mobile UI and network testing for Android, iOS, and React Native apps, built in Rust.',
      logo: {
        src: '../assets/logos/oxium-symbol-gradient.svg',
      },
      favicon: '/favicon.svg',
      head: [
        isPreview
          ? { tag: 'meta', attrs: { name: 'robots', content: 'noindex, nofollow' } }
          : {
              tag: 'meta',
              attrs: {
                name: 'robots',
                content: 'index, follow, max-image-preview:large, max-snippet:-1, max-video-preview:-1',
              },
            },
        ...(googleSiteVerification
          ? [{ tag: 'meta', attrs: { name: 'google-site-verification', content: googleSiteVerification } }]
          : []),
        { tag: 'meta', attrs: { name: 'theme-color', content: '#09090b' } },
        {
          tag: 'meta',
          attrs: {
            name: 'keywords',
            content:
              'mobile E2E testing, Rust, Android automation, iOS automation, React Native testing, Appium alternative, Detox alternative, NetMock, MCP mobile testing',
          },
        },
        { tag: 'meta', attrs: { name: 'author', content: 'oxium Contributors' } },
        { tag: 'link', attrs: { rel: 'apple-touch-icon', href: `${normalizedBase}/apple-touch-icon.png` } },
        { tag: 'link', attrs: { rel: 'manifest', href: `${normalizedBase}/site.webmanifest` } },
        { tag: 'meta', attrs: { property: 'og:type', content: 'website' } },
        { tag: 'meta', attrs: { property: 'og:site_name', content: 'oxium' } },
        { tag: 'meta', attrs: { property: 'og:locale', content: 'en_US' } },
        { tag: 'meta', attrs: { property: 'og:image', content: ogImageUrl } },
        { tag: 'meta', attrs: { property: 'og:image:type', content: 'image/png' } },
        { tag: 'meta', attrs: { property: 'og:image:width', content: '1280' } },
        { tag: 'meta', attrs: { property: 'og:image:height', content: '420' } },
        { tag: 'meta', attrs: { property: 'og:image:alt', content: 'oxium — Deterministic mobile UI & network testing built in Rust' } },
        { tag: 'meta', attrs: { name: 'twitter:card', content: 'summary_large_image' } },
        { tag: 'meta', attrs: { name: 'twitter:image', content: ogImageUrl } },
        { tag: 'meta', attrs: { name: 'twitter:image:alt', content: 'oxium — Deterministic mobile UI & network testing built in Rust' } },
        { tag: 'link', attrs: { rel: 'sitemap', href: `${normalizedBase}/sitemap-index.xml` } },
        {
          tag: 'script',
          attrs: { type: 'application/ld+json' },
          content: JSON.stringify({
            '@context': 'https://schema.org',
            '@graph': [
              {
                '@type': 'Organization',
                '@id': `${canonicalOrigin}/#organization`,
                name: 'oxium',
                url: `${canonicalOrigin}/`,
                logo: `${canonicalOrigin}/apple-touch-icon.png`,
                sameAs: [
                  'https://github.com/mstieblov/oxium',
                  'https://discord.gg/Ph2FPjfPXK',
                ],
              },
              {
                '@type': 'WebSite',
                '@id': `${canonicalOrigin}/#website`,
                name: 'oxium',
                url: `${canonicalOrigin}/`,
                description:
                  'Fast, reliable mobile UI and network testing for Android, iOS, and React Native apps, built in Rust.',
                publisher: { '@id': `${canonicalOrigin}/#organization` },
              },
              {
                '@type': 'SoftwareApplication',
                '@id': `${canonicalOrigin}/#software`,
                name: 'oxium',
                softwareVersion: latestVersion,
                applicationCategory: 'DeveloperApplication',
                operatingSystem: 'Linux, macOS, Windows, Android, iOS',
                description:
                  'Deterministic mobile UI and network automation engine written in Rust for Android, iOS, and React Native apps.',
                url: `${canonicalOrigin}/`,
                codeRepository: 'https://github.com/mstieblov/oxium',
                downloadUrl: `${canonicalOrigin}/getting-started/installation/`,
                license: 'https://opensource.org/licenses/Apache-2.0',
                author: { '@id': `${canonicalOrigin}/#organization` },
                offers: {
                  '@type': 'Offer',
                  price: '0',
                  priceCurrency: 'USD',
                },
              },
            ],
          }),
        },
        ...(gaMeasurementId
          ? [
              {
                tag: 'script',
                attrs: {
                  async: true,
                  src: `https://www.googletagmanager.com/gtag/js?id=${gaMeasurementId}`,
                },
              },
              {
                tag: 'script',
                content: `window.dataLayer = window.dataLayer || [];
function gtag(){dataLayer.push(arguments);}
gtag('js', new Date());
gtag('config', '${gaMeasurementId}', { anonymize_ip: true });`,
              },
            ]
          : []),
        { tag: 'link', attrs: { rel: 'preconnect', href: 'https://fonts.googleapis.com' } },
        { tag: 'link', attrs: { rel: 'preconnect', href: 'https://fonts.gstatic.com', crossorigin: '' } },
        {
          tag: 'link',
          attrs: {
            rel: 'stylesheet',
            href: 'https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&family=JetBrains+Mono:wght@400;500;600;700&family=Space+Grotesk:wght@500;600;700&display=swap',
          },
        },
        {
          tag: 'link',
          attrs: {
            rel: 'alternate',
            type: 'text/plain',
            href: `${normalizedBase}/llms.txt`,
            title: 'LLM documentation index',
          },
        },
        {
          tag: 'link',
          attrs: {
            rel: 'alternate',
            type: 'text/plain',
            href: `${normalizedBase}/llms-full.txt`,
            title: 'Full LLM documentation corpus',
          },
        },
        {
          tag: 'script',
          content: `(() => {
            try {
              const key = 'starlight-theme';
              const saved = localStorage.getItem(key);
              const next = saved === 'light' ? 'light' : 'dark';
              localStorage.setItem(key, next);
              document.documentElement.dataset.theme = next;
            } catch {
              document.documentElement.dataset.theme = 'dark';
            }
          })();`,
        },
      ],
      components: {
        Header: './src/components/Header.astro',
        Footer: './src/components/Footer.astro',
      },
      social: [
        {
          icon: 'github',
          label: 'GitHub',
          href: 'https://github.com/mstieblov/oxium',
        },
      ],
      editLink: {
        baseUrl: 'https://github.com/mstieblov/oxium/edit/main/docs/',
      },
      customCss: ['./src/styles/custom.css'],
      sidebar: [
        {
          label: 'Getting Started',
          items: [
            { label: 'Installation', slug: 'getting-started/installation' },
            { label: 'Platforms', slug: 'platforms' },
            { label: 'Writing Tests', slug: 'getting-started/writing-tests' },
            { label: 'Running Tests', slug: 'getting-started/running-tests' },
          ],
        },
        {
          label: 'Guides',
          items: [
            {
              label: 'Core Workflow',
              items: [
                { label: 'Locators', slug: 'guides/locators' },
                { label: 'Actions & UI Quiescence', slug: 'guides/actions-and-quiescence' },
                { label: 'Assertions (expect)', slug: 'guides/assertions' },
              ],
            },
            {
              label: 'Network & NetMock',
              items: [
                { label: 'Overview & HTTP Mocking', slug: 'guides/network-and-wiremock' },
                { label: 'WebSocket Mocking', slug: 'guides/network-websockets' },
                { label: 'gRPC & gRPC-Web Mocking', slug: 'guides/network-grpc' },
                { label: 'GraphQL Mocking', slug: 'guides/network-graphql' },
                { label: 'NetMock Mapping Reference', slug: 'guides/wiremock-matching-reference' },
              ],
            },
            {
              label: 'Test Design & Migration',
              items: [
                { label: 'Page Object Model (POM)', slug: 'guides/page-object-model' },
                { label: 'Test Structure & Isolation', slug: 'guides/test-structure-and-isolation' },
                { label: 'Best Practices', slug: 'guides/best-practices' },
                { label: 'Causal Recorder & Codegen', slug: 'guides/causal-recorder-and-codegen' },
                { label: 'Migrating from Appium & Detox', slug: 'guides/migrating-from-appium-and-detox' },
              ],
            },
          ],
        },
        {
          label: 'Agentic & MCP',
          items: [
            { label: 'Overview & Setup', slug: 'agentic-mcp' },
            { label: 'Tools & Resources', slug: 'mcp/tools-and-resources' },
            { label: 'Workflows & Recipes', slug: 'mcp/workflows' },
            { label: 'Token Efficiency & Batching', slug: 'mcp/token-efficiency' },
            { label: 'Multi-MCP & Hardening', slug: 'mcp/security-and-multi-mcp' },
          ],
        },
        {
          label: 'Device Controls & Scenarios',
          items: [
            { label: 'Overview & Support Matrix', slug: 'guides/device-controls-and-scenarios' },
            {
              label: 'App & Permissions',
              items: [
                { label: 'Permissions Handling', slug: 'device-controls/permissions' },
                { label: 'Orientation, Lifecycle & Metadata', slug: 'device-controls/orientation-and-lifecycle' },
                { label: 'Files & Media Upload', slug: 'device-controls/files-and-media' },
              ],
            },
            {
              label: 'Environment & Hardware',
              items: [
                { label: 'Appearance, Locale & Geolocation', slug: 'device-controls/environment' },
                { label: 'Network Conditions & Throttling', slug: 'device-controls/network-conditions' },
                { label: 'Hardware, Power & Biometrics', slug: 'device-controls/hardware-and-biometrics' },
              ],
            },
            {
              label: 'Interactions & Web',
              items: [
                { label: 'Queries, Gestures, Clipboard & Visual Diff', slug: 'device-controls/queries-and-gestures' },
                { label: 'Android Automotive OS (AAOS)', slug: 'device-controls/android-automotive' },
                { label: 'WebView & Hybrid Contexts', slug: 'device-controls/webview' },
              ],
            },
          ],
        },
        {
          label: 'CI & Advisors',
          items: [
            { label: 'GitHub Actions CI', slug: 'ci/github-actions' },
            { label: 'Parallelism & Sharding', slug: 'ci/parallelism-and-sharding' },
            { label: 'CI Advisors & Troubleshooting', slug: 'ci/advisors-and-troubleshooting' },
          ],
        },
        {
          label: 'API Reference',
          items: [
            { label: 'AppDriver', slug: 'api/app-driver' },
            { label: 'ElementLocator', slug: 'api/element-locator' },
            { label: 'NetworkController & NetMock', slug: 'api/network-controller' },
            { label: 'Assertions (expect)', slug: 'api/assertions' },
            { label: 'Sessions, connect() & Fixtures', slug: 'api/session-and-fixtures' },
          ],
        },
        {
          label: 'Architecture & CLI',
          items: [
            { label: 'System Overview', slug: 'overview' },
            { label: 'Configuration & CLI', slug: 'configuration-and-cli' },
            { label: 'Flight Recorder & Traces', slug: 'reporting-and-traces' },
            { label: 'Crates & Wire Protocol', slug: 'modules-and-protocol' },
          ],
        },
        {
          label: 'SDK Quickstarts',
          collapsed: true,
          items: [
            { label: 'Python Getting Started', slug: 'python/getting-started' },
            { label: 'Python Specs & NetMock', slug: 'python/specs-and-wiremock' },
            { label: 'Node.js Getting Started', slug: 'node/getting-started' },
            { label: 'Node.js Specs & NetMock', slug: 'node/specs-and-wiremock' },
            { label: 'JVM (Java & Kotlin) Getting Started', slug: 'jvm/getting-started' },
            { label: 'JVM Specs & NetMock', slug: 'jvm/specs-and-wiremock' },
          ],
        },
        {
          label: 'Changelog',
          items: [
            { label: 'All Releases', link: '/changelog/' },
            ...latestChangelog,
            ...(olderChangelogItems.length > 0
              ? [
                  {
                    label: 'Older Releases',
                    collapsed: true,
                    items: olderChangelogItems,
                  },
                ]
              : []),
          ],
        },
      ],
    }),
  ],
});

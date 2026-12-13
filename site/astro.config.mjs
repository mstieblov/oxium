import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

const siteUrl =
  process.env.ASTRO_SITE ??
  (process.env.VERCEL_URL ? `https://${process.env.VERCEL_URL}` : 'https://mstieblov.github.io');
const basePath = process.env.ASTRO_BASE ?? (process.env.VERCEL ? '/' : '/oxium');

export default defineConfig({
  site: siteUrl,
  base: basePath,
  vite: {
    server: {
      fs: {
        allow: ['..'],
      },
    },
  },
  integrations: [
    starlight({
      title: 'Oxium',
      description:
        'Enterprise-grade, deterministic Rust mobile UI & MITM WireMock automation engine for Native and React Native apps.',
      logo: {
        light: '../assets/logos/oxium-horizontal-light.svg',
        dark: '../assets/logos/oxium-horizontal-dark.svg',
        replacesTitle: true,
      },
      favicon: '/favicon.svg',
      components: {
        SiteTitle: './src/components/SiteTitle.astro',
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
          label: 'Python SDK',
          items: [
            { label: 'Getting Started', slug: 'python/getting-started' },
            { label: 'Specs, expect() & WireMock', slug: 'python/specs-and-wiremock' },
          ],
        },
        {
          label: 'Node.js (TS) SDK',
          items: [
            { label: 'Getting Started', slug: 'node/getting-started' },
            { label: 'Specs, expect() & WireMock', slug: 'node/specs-and-wiremock' },
          ],
        },
        {
          label: 'Core & Architecture',
          items: [
            { label: 'System Overview', slug: 'overview' },
            { label: 'Configuration & CLI', slug: 'configuration-and-cli' },
            { label: 'Agentic Spec Authoring (MCP)', slug: 'agentic-mcp' },
            { label: 'Flight Recorder & Traces', slug: 'reporting-and-traces' },
            { label: 'Crates & Wire Protocol', slug: 'modules-and-protocol' },
          ],
        },
        {
          label: 'Release',
          items: [
            { label: 'Publishing & Registries', slug: 'publishing-and-registries' },
            { label: 'Changelog', link: '/changelog/' },
          ],
        },
      ],
    }),
  ],
});

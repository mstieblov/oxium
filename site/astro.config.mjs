import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

const siteUrl = process.env.ASTRO_SITE ?? 'https://mstieblov.github.io';
const basePath = process.env.ASTRO_BASE ?? '/oxium';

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
          label: 'Start Here',
          items: [
            { label: 'Getting Started & CLI', slug: 'getting-started' },
            { label: 'System Overview', slug: 'overview' },
          ],
        },
        {
          label: 'Guides',
          items: [
            { label: 'Specs, expect() & WireMock', slug: 'specs-and-wiremock' },
            { label: 'Agentic Spec Authoring (MCP)', slug: 'agentic-mcp' },
            { label: 'Flight Recorder & Traces', slug: 'reporting-and-traces' },
          ],
        },
        {
          label: 'Internals & Release',
          items: [
            { label: 'Crates & Wire Protocol', slug: 'modules-and-protocol' },
            { label: 'Publishing & Registries', slug: 'publishing-and-registries' },
          ],
        },
      ],
    }),
  ],
});

import type { APIRoute } from 'astro';

export const GET: APIRoute = ({ site }) => {
  const isPreview = process.env.VERCEL_ENV === 'preview';
  if (isPreview) {
    return new Response('User-agent: *\nDisallow: /\n', {
      headers: { 'Content-Type': 'text/plain; charset=utf-8' },
    });
  }

  const base = import.meta.env.BASE_URL.replace(/\/$/, '');
  const origin = site ? site.toString().replace(/\/$/, '') : 'https://mstieblov.github.io';
  const sitemapUrl = `${origin}${base}/sitemap-index.xml`;

  const body = `User-agent: *\nAllow: /\n\nSitemap: ${sitemapUrl}\n`;
  return new Response(body, {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};

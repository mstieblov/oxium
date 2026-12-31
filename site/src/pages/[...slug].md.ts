import type { APIRoute, GetStaticPaths } from 'astro';
import { getAllDocSlugs, getRootUrl, renderDocMarkdown } from '../lib/llms';

export const getStaticPaths: GetStaticPaths = () => {
  return getAllDocSlugs().map((slug) => ({
    params: { slug },
  }));
};

export const GET: APIRoute = ({ params, site }) => {
  const slug = params.slug;
  if (!slug) {
    return new Response('Not found', { status: 404 });
  }
  const root = getRootUrl(site);
  const body = renderDocMarkdown(slug, root);

  return new Response(body, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};

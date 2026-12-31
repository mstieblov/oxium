import type { APIRoute } from 'astro';
import { getRootUrl, renderChangelogMarkdown } from '../lib/llms';

export const GET: APIRoute = ({ site }) => {
  const root = getRootUrl(site);
  const body = renderChangelogMarkdown(root);

  return new Response(body, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};

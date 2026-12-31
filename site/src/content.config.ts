import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';
import { z } from 'astro/zod';
import { docsSchema } from '@astrojs/starlight/schema';

export const collections = {
  docs: defineCollection({
    loader: glob({
      pattern: ['**/*.{md,mdx}', '!publishing-and-registries.md', '!superpowers/**'],
      base: '../docs',
    }),
    schema: docsSchema(),
  }),
  blog: defineCollection({
    loader: glob({
      pattern: ['**/*.{md,mdx}'],
      base: './src/content/blog',
    }),
    schema: z.object({
      title: z.string(),
      description: z.string(),
      date: z.coerce.date(),
      author: z.string().default('oxium Contributors'),
      tags: z.array(z.string()).default([]),
      readTime: z.string().optional(),
      draft: z.boolean().default(false),
    }),
  }),
};

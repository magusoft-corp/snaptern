import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';
import { z } from 'astro/zod';

export const sections = ['Getting started', 'Using Snaptern', 'Automation and AI agents'] as const;

const docs = defineCollection({
  loader: glob({ pattern: '**/*.md', base: './src/content/docs' }),
  schema: z.object({
    title: z.string(),
    description: z.string().max(170),
    section: z.enum(sections),
    order: z.number(),
    sidebarLabel: z.string().optional(),
  }),
});

export const collections = { docs };

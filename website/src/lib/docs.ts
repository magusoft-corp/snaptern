import { getCollection, type CollectionEntry } from 'astro:content';
import { sections } from '../content.config';

export type Doc = CollectionEntry<'docs'>;

export const docPath = (doc: Doc) => (doc.id === 'index' ? '/docs/' : `/docs/${doc.id}/`);
export const docLabel = (doc: Doc) => doc.data.sidebarLabel ?? doc.data.title;

export async function sortedDocs(): Promise<Doc[]> {
  const docs = await getCollection('docs');
  return docs.sort(
    (a, b) => sections.indexOf(a.data.section) - sections.indexOf(b.data.section) || a.data.order - b.data.order,
  );
}

export async function sidebar() {
  const docs = await sortedDocs();
  return sections.map((section) => ({ section, items: docs.filter((d) => d.data.section === section) }));
}

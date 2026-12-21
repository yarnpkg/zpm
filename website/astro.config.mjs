import react                  from '@astrojs/react';
import sitemap                from '@astrojs/sitemap';
import tailwindcss            from '@tailwindcss/vite';
import {defineConfig}         from 'astro/config';
import remarkDirective        from 'remark-directive';

import playgroundAssets       from './plugins/playground-assets.mjs';
import playgroundYarn         from './plugins/playground-yarn.mjs';
import rehypeDocs             from './plugins/rehype-docs.mjs';
import rehypeFootnoteTooltips from './plugins/rehype-footnote-tooltips.mjs';
import remarkAutolinkFields   from './plugins/remark-autolink-fields.mjs';
import remarkBluesky          from './plugins/remark-bluesky.mjs';
import remarkDocs             from './plugins/remark-docs.mjs';
import remarkMermaid          from './plugins/remark-mermaid.mjs';

export default defineConfig({
  site: `https://v6.yarnpkg.com`,
  devToolbar: {
    enabled: false,
  },
  integrations: [react(), sitemap({filter: page => !page.includes(`/presentation/`)}), playgroundAssets(), playgroundYarn()],
  build: {
    format: `file`,
  },
  vite: {
    plugins: [tailwindcss()],
    optimizeDeps: {
      include: [
        `prettier/standalone`,
        `prettier/plugins/babel`,
        `prettier/plugins/estree`,
        `prettier/plugins/typescript`,
        `prettier/plugins/postcss`,
        `prettier/plugins/html`,
        `prettier/plugins/markdown`,
        `prettier/plugins/yaml`,
      ],
    },
  },
  markdown: {
    syntaxHighlight: false,
    remarkPlugins: [remarkDirective, remarkBluesky, remarkMermaid, remarkDocs, remarkAutolinkFields],
    rehypePlugins: [rehypeDocs, rehypeFootnoteTooltips],
  },
});

import rehypeRaw       from 'rehype-raw';
import rehypeStringify from 'rehype-stringify';
import remarkGfm       from 'remark-gfm';
import remarkParse     from 'remark-parse';
import remarkRehype    from 'remark-rehype';
import {unified}       from 'unified';

/*
  Readmes are written by anyone who publishes a package. They're rendered
  the way registries do: GitHub-flavored Markdown with the HTML it allows,
  minus anything that could run code or pass for the page itself (scripts,
  styles, forms, frames, event handlers, javascript: links, ...). What's
  left is an allowlist of tags and attributes.
*/

type HastNode = {
  type: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: Array<HastNode>;
};

// Removed along with their content.
const DROPPED_TAGS = new Set([
  `base`, `button`, `embed`, `form`, `frame`, `frameset`, `head`, `iframe`, `link`, `math`,
  `meta`, `noscript`, `object`, `option`, `script`, `select`, `style`, `svg`, `template`,
  `textarea`, `title`,
]);

// Kept as they are; any other element is replaced by its content.
const ALLOWED_TAGS = new Set([
  `a`, `abbr`, `b`, `blockquote`, `br`, `caption`, `code`, `dd`, `del`, `details`, `div`, `dl`, `dt`,
  `em`, `figcaption`, `figure`, `h1`, `h2`, `h3`, `h4`, `h5`, `h6`, `hr`, `i`, `img`, `input`, `ins`,
  `kbd`, `li`, `mark`, `ol`, `p`, `picture`, `pre`, `q`, `s`, `samp`, `small`, `source`, `span`,
  `strike`, `strong`, `sub`, `summary`, `sup`, `table`, `tbody`, `td`, `tfoot`, `th`, `thead`, `tr`,
  `tt`, `u`, `ul`, `var`,
]);

const ALLOWED_PROPERTIES: Record<string, Array<string>> = {
  '*': [`align`, `dir`, `lang`, `title`],
  a: [`href`],
  code: [`className`],
  details: [`open`],
  img: [`alt`, `height`, `src`, `width`],
  input: [`checked`, `type`],
  li: [`className`],
  ol: [`start`],
  source: [`media`, `srcSet`, `type`],
  td: [`colSpan`, `rowSpan`],
  th: [`colSpan`, `rowSpan`, `scope`],
  ul: [`className`],
};

export interface ReadmeContext {
  /** Where the files of the package are, for the images it links to. */
  filesUrl: string;
  /** The repository on GitHub, for the documents it links to. */
  github: {owner: string, repo: string, directory: string | null} | null;
}

function isSafeUrl(url: string) {
  try {
    return [`http:`, `https:`, `mailto:`].includes(new URL(url).protocol);
  } catch {
    return false;
  }
}

function resolveUrl(url: string, kind: `link` | `image`, context: ReadmeContext): string | null {
  url = url.trim();

  if (url.startsWith(`#`))
    return url;

  if (url.startsWith(`//`))
    url = `https:${url}`;

  if (/^[a-z][a-z0-9+.-]*:/i.test(url))
    return isSafeUrl(url) ? url : null;

  // Relative to the readme, which is at the root of the package (and of its
  // folder in the repository).
  const path = url.replace(/^\.?\//, ``);

  if (context.github) {
    const {owner, repo, directory} = context.github;
    const fullPath = directory ? `${directory.replace(/\/$/, ``)}/${path}` : path;

    return kind === `image`
      ? `https://raw.githubusercontent.com/${owner}/${repo}/HEAD/${fullPath}`
      : `https://github.com/${owner}/${repo}/blob/HEAD/${fullPath}`;
  }

  return new URL(path, context.filesUrl).href;
}

function textOf(node: HastNode): string {
  if (node.type === `text`)
    return node.value ?? ``;

  return (node.children ?? []).map(textOf).join(``);
}

/** How GitHub names the anchors of headings, which readmes link to. */
function slugify(text: string) {
  return text.trim().toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, ``).replace(/\s/g, `-`);
}

function sanitizeChildren(parent: HastNode, context: ReadmeContext, slugs: Map<string, number>) {
  const children: Array<HastNode> = [];

  for (const child of parent.children ?? []) {
    if (child.type === `text`) {
      children.push(child);
      continue;
    }

    if (child.type !== `element` || !child.tagName)
      // Comments, doctypes, and raw nodes that rehype-raw left over.
      continue;


    const tag = child.tagName.toLowerCase();

    if (DROPPED_TAGS.has(tag))
      continue;

    sanitizeChildren(child, context, slugs);

    if (!ALLOWED_TAGS.has(tag)) {
      children.push(...child.children ?? []);
      continue;
    }

    const allowed = new Set([...ALLOWED_PROPERTIES[`*`], ...ALLOWED_PROPERTIES[tag] ?? []]);
    const properties: Record<string, unknown> = {};

    for (const [key, value] of Object.entries(child.properties ?? {}))
      if (allowed.has(key))
        properties[key] = value;

    if (`className` in properties) {
      const classes = (Array.isArray(properties.className) ? properties.className : []).filter(name => {
        return typeof name === `string` && /^(language-[\w-]+|task-list-item|contains-task-list)$/.test(name);
      });

      if (classes.length > 0) {
        properties.className = classes;
      } else {
        delete properties.className;
      }
    }

    // Only the checkboxes of task lists.
    if (tag === `input`) {
      if (properties.type !== `checkbox`)
        continue;

      properties.disabled = true;
    }

    if (tag === `a` && typeof properties.href === `string`) {
      const href = resolveUrl(properties.href, `link`, context);

      if (href === null) {
        delete properties.href;
      } else {
        properties.href = href;

        if (!href.startsWith(`#`)) {
          properties.target = `_blank`;
          properties.rel = [`noopener`, `noreferrer`];
        }
      }
    }

    if (tag === `img` || tag === `source`) {
      for (const key of [`src`, `srcSet`]) {
        if (typeof properties[key] !== `string`)
          continue;

        const resolved = key === `srcSet`
          ? (properties[key] as string).split(`,`).map(candidate => {
            const [url, ...descriptors] = candidate.trim().split(/\s+/);
            const resolved = resolveUrl(url, `image`, context);
            return resolved ? [resolved, ...descriptors].join(` `) : null;
          }).filter(Boolean).join(`, `)
          : resolveUrl(properties[key] as string, `image`, context);

        if (resolved) {
          properties[key] = resolved;
        } else {
          delete properties[key];
        }
      }

      if (tag === `img`) {
        properties.loading = `lazy`;
      }
    }

    if (/^h[1-6]$/.test(tag)) {
      const slug = slugify(textOf(child));
      const count = slugs.get(slug) ?? 0;

      slugs.set(slug, count + 1);
      properties.id = count > 0 ? `${slug}-${count}` : slug;
    }

    children.push({...child, tagName: tag, properties});
  }

  parent.children = children;
}

function rehypeSanitizeReadme(context: ReadmeContext) {
  return (tree: HastNode) => {
    sanitizeChildren(tree, context, new Map());
  };
}

export function renderReadme(markdown: string, context: ReadmeContext): string {
  const processor = unified()
    .use(remarkParse)
    .use(remarkGfm)
    .use(remarkRehype, {allowDangerousHtml: true})
    .use(rehypeRaw)
    .use(rehypeSanitizeReadme, context)
    .use(rehypeStringify);

  return String(processor.processSync(markdown));
}

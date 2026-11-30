import Markdown, {type Components} from 'react-markdown';
import {useEffect, useState}       from 'react';
import rehypeGithubAlert           from 'rehype-github-alert';
import rehypeGithubEmoji           from 'rehype-github-emoji';
import rehypeRaw                   from 'rehype-raw';
import remarkGfm                   from 'remark-gfm';

import {useDaemon}                 from '../lib/daemon-context';

const MIME_TYPES: Record<string, string> = {
  png: `image/png`,
  jpg: `image/jpeg`,
  jpeg: `image/jpeg`,
  gif: `image/gif`,
  webp: `image/webp`,
  svg: `image/svg+xml`,
  bmp: `image/bmp`,
  ico: `image/x-icon`,
};

function getMimeType(src: string): string {
  const ext = src.split(`.`).pop()?.toLowerCase() ?? ``;
  return MIME_TYPES[ext] ?? `application/octet-stream`;
}

function isRelativeUrl(src: string): boolean {
  return !/^[a-z][a-z0-9+.-]*:/i.test(src) && !src.startsWith(`//`);
}

/** Images of the README are read from the project through the daemon. */
function ProjectImage({src, alt, ...props}: React.ImgHTMLAttributes<HTMLImageElement>) {
  const daemon = useDaemon();
  const [dataUri, setDataUri] = useState<string | null>(null);

  const source = typeof src === `string` ? src : ``;
  const isRelative = isRelativeUrl(source);

  useEffect(() => {
    if (!daemon || !isRelative || !source)
      return undefined;

    let cancelled = false;
    let blobUrl: string | null = null;

    const path = source.replace(/^\.\//, ``).split(/[?#]/)[0]!;

    daemon.readFile(decodeURIComponent(path)).then(result => {
      if (cancelled || !result)
        return;

      if (result.encoding === `base64`) {
        setDataUri(`data:${getMimeType(path)};base64,${result.content}`);
      } else {
        blobUrl = URL.createObjectURL(new Blob([result.content], {type: getMimeType(path)}));
        setDataUri(blobUrl);
      }
    }).catch(() => {
      // The image isn't available; nothing gets shown.
    });

    return () => {
      cancelled = true;
      if (blobUrl) {
        URL.revokeObjectURL(blobUrl);
      }
    };
  }, [daemon, source, isRelative]);

  if (!isRelative)
    return <img src={source} alt={alt} {...props} />;

  if (!dataUri)
    return null;

  return <img src={dataUri} alt={alt} {...props} />;
}

function Link({href, children, ...props}: React.AnchorHTMLAttributes<HTMLAnchorElement>) {
  const external = typeof href === `string` && /^https?:/.test(href);
  return (
    <a href={href} {...props} {...external ? {target: `_blank`, rel: `noreferrer`} : {}}>
      {children}
    </a>
  );
}

const components: Components = {
  img: ProjectImage,
  a: Link,
};

const remarkPlugins = [remarkGfm];
const rehypePlugins = [rehypeRaw, rehypeGithubAlert, rehypeGithubEmoji];

export function ReadmeMarkdown({content, className}: {content: string, className?: string}) {
  return (
    <article className={`prose-yarn ${className ?? ``}`}>
      <Markdown remarkPlugins={remarkPlugins} rehypePlugins={rehypePlugins} components={components}>
        {content}
      </Markdown>
    </article>
  );
}

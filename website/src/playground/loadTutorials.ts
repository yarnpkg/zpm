import {readdir, readFile, stat}                                                              from 'node:fs/promises';
import path                                                                                   from 'node:path';
import {fileURLToPath}                                                                        from 'node:url';
import rehypeStringify                                                                        from 'rehype-stringify';
import remarkGfm                                                                              from 'remark-gfm';
import remarkParse                                                                            from 'remark-parse';
import remarkRehype                                                                           from 'remark-rehype';
import {createCssVariablesTheme, createHighlighter}                                           from 'shiki';
import {unified}                                                                              from 'unified';
import {visit}                                                                                from 'unist-util-visit';

import type {PlaygroundCheck, PlaygroundFile, PlaygroundTutorial, PlaygroundTutorialManifest} from './types';

// Each tutorial is a folder named `<order>-<id>` holding:
//
//   _tutorial.json   its title, description, goals and initially opened files
//   _tutorial.md     the text shown next to the editor
//   anything else    the project the tutorial starts from
//
// In the markdown, `sh` code blocks get a button that types them into the
// terminal, and `[label](file:some/path)` links open that file in the editor.
const manifestName = `_tutorial.json`;
const contentName = `_tutorial.md`;

const shellLanguages = new Set([`bash`, `sh`, `shell`]);
const highlightLanguages = [`javascript`, `json`, `typescript`, `yaml`];

const cssVarsTheme = createCssVariablesTheme({
  name: `css-variables`,
  variablePrefix: `--shiki-`,
  variableDefaults: {},
  fontStyle: true,
});

type LoadPlaygroundTutorialsOptions = {
  /** The Node.js release the playground is able to install. */
  nodeVersion: string;
  yarnVersion: string;
};

type HastNode = {
  children?: Array<HastNode>;
  properties?: Record<string, unknown>;
  tagName?: string;
  type: string;
  value?: string;
};

let highlighterPromise: ReturnType<typeof createHighlighter> | undefined;

function getHighlighter() {
  return highlighterPromise ??= createHighlighter({langs: highlightLanguages, themes: [cssVarsTheme]});
}

async function resolveTutorialsPath() {
  const candidates = [
    path.join(process.cwd(), `src/playground/tutorials`),
    path.join(process.cwd(), `website/src/playground/tutorials`),
    fileURLToPath(new URL(`./tutorials`, import.meta.url)),
  ];

  for (const candidate of candidates) {
    try {
      if ((await stat(candidate)).isDirectory()) {
        return candidate;
      }
    } catch {
      // Keep trying the other known source locations.
    }
  }

  throw new Error(`Couldn't find the playground tutorials directory`);
}

function isRelativePath(value: unknown): value is string {
  return typeof value === `string` && value.length > 0 && !value.startsWith(`/`) && !value.split(`/`).includes(`..`);
}

function isPathAndText(value: unknown): value is {path: string, text: string} {
  if (typeof value !== `object` || value === null)
    return false;

  const {path: checkPath, text} = value as Record<string, unknown>;
  return isRelativePath(checkPath) && typeof text === `string` && text.length > 0;
}

function assertCheck(folder: string, value: unknown): asserts value is PlaygroundCheck {
  const check = (typeof value === `object` && value !== null ? value : {}) as Record<string, unknown>;

  if (typeof check.label !== `string` || check.label.length === 0)
    throw new Error(`${folder}/${manifestName}: every check must define a non-empty "label"`);

  const conditions = [
    isRelativePath(check.exists),
    isRelativePath(check.missing),
    isPathAndText(check.contains),
    isPathAndText(check.lacks),
  ];

  if (conditions.filter(Boolean).length !== 1) {
    throw new Error(`${folder}/${manifestName}: check "${check.label}" must define exactly one of "exists", "missing", "contains", or "lacks"`);
  }
}

function assertManifest(folder: string, value: unknown): asserts value is PlaygroundTutorialManifest {
  if (typeof value !== `object` || value === null)
    throw new Error(`${folder}/${manifestName} must contain a JSON object`);

  const manifest = value as Record<string, unknown>;

  for (const field of [`title`, `description`]) {
    if (typeof manifest[field] !== `string` || manifest[field].length === 0) {
      throw new Error(`${folder}/${manifestName} must define a non-empty "${field}"`);
    }
  }

  if (manifest.open !== undefined && !(Array.isArray(manifest.open) && manifest.open.every(isRelativePath)))
    throw new Error(`${folder}/${manifestName} "open" must be a list of relative paths when set`);

  if (manifest.checks !== undefined && !Array.isArray(manifest.checks))
    throw new Error(`${folder}/${manifestName} "checks" must be a list when set`);

  for (const check of (manifest.checks ?? []) as Array<unknown>) {
    assertCheck(folder, check);
  }
}

function compareNames(a: string, b: string) {
  return a.localeCompare(b, `en`, {numeric: true});
}

function applyPlaceholders(content: string, {nodeVersion, yarnVersion}: LoadPlaygroundTutorialsOptions) {
  return content
    .replaceAll(`{{YARN_VERSION}}`, yarnVersion)
    .replaceAll(`{{NODE_VERSION}}`, nodeVersion)
    .replaceAll(`{{NODE_MAJOR}}`, nodeVersion.split(`.`)[0]);
}

async function loadFiles(absoluteFolder: string, relativeFolder: string, options: LoadPlaygroundTutorialsOptions): Promise<Array<PlaygroundFile>> {
  const files: Array<PlaygroundFile> = [];

  const dirents = (await readdir(absoluteFolder, {withFileTypes: true}))
    .sort((a, b) => compareNames(a.name, b.name));

  for (const dirent of dirents) {
    const entryPath = relativeFolder ? `${relativeFolder}/${dirent.name}` : dirent.name;
    const absolutePath = path.join(absoluteFolder, dirent.name);

    if (dirent.isDirectory()) {
      files.push(...await loadFiles(absolutePath, entryPath, options));
    } else if (dirent.isFile() && entryPath !== manifestName && entryPath !== contentName) {
      files.push({
        content: applyPlaceholders(await readFile(absolutePath, `utf8`), options),
        path: entryPath,
      });
    }
  }

  return files;
}

function textOf(node: HastNode): string {
  if (node.type === `text`)
    return node.value ?? ``;

  return (node.children ?? []).map(textOf).join(``);
}

function element(tagName: string, properties: Record<string, unknown>, children: Array<HastNode>): HastNode {
  return {type: `element`, tagName, properties, children};
}

function rehypePlayground(highlighter: Awaited<ReturnType<typeof createHighlighter>>) {
  return (tree: HastNode) => {
    visit(tree as any, `element`, (node: HastNode, index: number | undefined, parent: HastNode | undefined) => {
      if (node.tagName === `a` && typeof node.properties?.href === `string`) {
        const href = node.properties.href;

        if (href.startsWith(`file:`))
          // Handled by the tutorial pane, which opens the file in the editor.
          node.properties = {href: `#`, className: [`pg-file-link`], dataOpen: href.slice(`file:`.length)};
        else
          // Leaving the page would throw the sandbox away.
          node.properties = {...node.properties, target: `_blank`, rel: `noreferrer`};


        return;
      }

      if (node.tagName !== `pre` || !parent || index === undefined)
        return;

      const code = node.children?.find(child => child.tagName === `code`);
      if (!code)
        return;

      const classNames = (code.properties?.className ?? []) as Array<string>;
      const language = classNames.find(name => name.startsWith(`language-`))?.slice(`language-`.length);
      const source = textOf(code).replace(/\n$/, ``);

      if (language && shellLanguages.has(language)) {
        parent.children![index] = element(`div`, {className: [`pg-command`]}, [
          element(`pre`, {}, [element(`code`, {}, [{type: `text`, value: source}])]),
          element(`button`, {type: `button`, className: [`pg-command-run`], dataRun: source, title: `Run in the terminal`}, [{type: `text`, value: `Run`}]),
        ]);
      } else if (language && highlightLanguages.includes(language)) {
        const highlighted = highlighter.codeToHast(source, {lang: language, theme: `css-variables`}) as unknown as HastNode;
        const pre = highlighted.children?.find(child => child.tagName === `pre`);

        if (pre) {
          pre.properties = {className: [`pg-snippet`]};
          parent.children![index] = pre;
        }
      } else {
        node.properties = {className: [`pg-snippet`]};
      }
    });
  };
}

async function renderContent(markdown: string) {
  const highlighter = await getHighlighter();

  const file = await unified()
    .use(remarkParse)
    .use(remarkGfm)
    .use(remarkRehype)
    .use(() => rehypePlayground(highlighter) as any)
    .use(rehypeStringify)
    .process(markdown);

  return String(file);
}

async function loadTutorial(tutorialsPath: string, folder: string, options: LoadPlaygroundTutorialsOptions): Promise<PlaygroundTutorial> {
  const absoluteFolder = path.join(tutorialsPath, folder);

  const manifest = JSON.parse(await readFile(path.join(absoluteFolder, manifestName), `utf8`)) as unknown;
  assertManifest(folder, manifest);

  const content = applyPlaceholders(await readFile(path.join(absoluteFolder, contentName), `utf8`), options);
  const files = await loadFiles(absoluteFolder, ``, options);

  for (const openPath of manifest.open ?? []) {
    if (!files.some(file => file.path === openPath)) {
      throw new Error(`${folder}/${manifestName} opens "${openPath}", which isn't part of the tutorial`);
    }
  }

  return {
    checks: manifest.checks ?? [],
    description: manifest.description,
    files,
    html: await renderContent(content),
    id: folder.replace(/^\d+-/, ``),
    open: manifest.open ?? [],
    title: manifest.title,
  };
}

export async function loadPlaygroundTutorials(options: LoadPlaygroundTutorialsOptions): Promise<Array<PlaygroundTutorial>> {
  const tutorialsPath = await resolveTutorialsPath();

  const folders = (await readdir(tutorialsPath, {withFileTypes: true}))
    .filter(dirent => dirent.isDirectory())
    .map(dirent => dirent.name)
    .sort(compareNames);

  return await Promise.all(folders.map(folder => loadTutorial(tutorialsPath, folder, options)));
}

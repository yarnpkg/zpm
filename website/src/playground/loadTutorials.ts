import {readdir, readFile, stat}                                                                              from 'node:fs/promises';
import path                                                                                                   from 'node:path';
import {fileURLToPath}                                                                                        from 'node:url';
import rehypeStringify                                                                                        from 'rehype-stringify';
import remarkGfm                                                                                              from 'remark-gfm';
import remarkParse                                                                                            from 'remark-parse';
import remarkRehype                                                                                           from 'remark-rehype';
import {createCssVariablesTheme, createHighlighter}                                                           from 'shiki';
import {unified}                                                                                              from 'unified';
import {visit}                                                                                                from 'unist-util-visit';

import type {PlaygroundCheck, PlaygroundFile, PlaygroundStep, PlaygroundTutorial, PlaygroundTutorialManifest} from './types';

// Each tutorial is a folder named `<order>-<id>` holding:
//
//   _tutorial.json   its title, description, checks and initially opened files
//   _tutorial.md     the text shown next to the editor
//   anything else    the project the tutorial starts from
//
// In the markdown:
//
//   - `sh` code blocks get a button that types them into the terminal. Each
//     one ends a step: what follows only shows up once the command has been
//     run (successfully, unless the block is tagged `sh fails`).
//   - `<!-- check: some-id -->` shows a check from the manifest, and makes
//     the step wait for it. That's how a step waits for a file to be edited.
//   - `[label](file:some/path)` links open that file in the editor.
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
  data?: {meta?: string | null};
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

  if (typeof check.id !== `string` || !/^[\w-]+$/.test(check.id))
    throw new Error(`${folder}/${manifestName}: every check must define an "id"`);

  if (typeof check.label !== `string` || check.label.length === 0)
    throw new Error(`${folder}/${manifestName}: check "${check.id}" must define a non-empty "label"`);

  const conditions = [
    isRelativePath(check.exists),
    isRelativePath(check.missing),
    isPathAndText(check.contains),
    isPathAndText(check.lacks),
  ];

  if (conditions.filter(Boolean).length !== 1) {
    throw new Error(`${folder}/${manifestName}: check "${check.id}" must define exactly one of "exists", "missing", "contains", or "lacks"`);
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
        const mayFail = (code.data?.meta ?? ``).split(/\s+/).includes(`fails`);

        parent.children![index] = element(`div`, {className: [`pg-command`], dataMayFail: mayFail ? `` : undefined}, [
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

/** Turns the `<!-- check: id -->` markers into the element showing that check. */
function remarkChecks(folder: string, checks: Array<PlaygroundCheck>) {
  return (tree: any) => {
    visit(tree, `html`, (node: any) => {
      const id = node.value.match(/^<!--\s*check:\s*([\w-]+)\s*-->$/)?.[1];
      if (!id)
        return;

      const check = checks.find(check => check.id === id);
      if (!check)
        throw new Error(`${folder}/${contentName} refers to the check "${id}", which ${manifestName} doesn't define`);

      // The page toggles `data-passed` on those as the project changes.
      node.type = `playgroundCheck`;
      node.data = {
        hName: `div`,
        hProperties: {className: [`pg-check`], dataCheck: id},
        hChildren: [
          element(`span`, {className: [`pg-check-marker`], ariaHidden: `true`}, []),
          element(`span`, {}, [{type: `text`, value: check.label}]),
        ],
      };
    });
  };
}

async function renderSteps(folder: string, markdown: string, checks: Array<PlaygroundCheck>): Promise<Array<PlaygroundStep>> {
  const highlighter = await getHighlighter();

  const processor = unified()
    .use(remarkParse)
    .use(remarkGfm)
    .use(() => remarkChecks(folder, checks))
    .use(remarkRehype)
    .use(() => rehypePlayground(highlighter) as any)
    .use(rehypeStringify);

  const tree = await processor.run(processor.parse(markdown)) as unknown as HastNode;

  const steps: Array<PlaygroundStep> = [];
  let nodes: Array<HastNode> = [];

  const closeStep = (command: PlaygroundStep[`command`]) => {
    steps.push({
      checks: nodes.flatMap(node => typeof node.properties?.dataCheck === `string` ? [node.properties.dataCheck] : []),
      command,
      html: processor.stringify({type: `root`, children: nodes} as any),
    });

    nodes = [];
  };

  for (const node of tree.children ?? []) {
    nodes.push(node);

    const classNames = (node.properties?.className ?? []) as Array<string>;
    if (!classNames.includes(`pg-command`))
      continue;

    const line = textOf(node.children![0]);
    if (line.includes(`\n`))
      throw new Error(`${folder}/${contentName}: commands must fit on a single line ("${line}")`);

    closeStep({line, mayFail: node.properties?.dataMayFail !== undefined});
  }

  // What follows the last command, if anything, is the conclusion.
  if (nodes.some(node => node.type === `element`))
    closeStep(null);

  const usedChecks = new Set(steps.flatMap(step => step.checks));

  for (const check of checks) {
    if (!usedChecks.has(check.id)) {
      throw new Error(`${folder}/${manifestName} defines the check "${check.id}", which ${contentName} never refers to`);
    }
  }

  return steps;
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
    id: folder.replace(/^\d+-/, ``),
    open: manifest.open ?? [],
    steps: await renderSteps(folder, content, manifest.checks ?? []),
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

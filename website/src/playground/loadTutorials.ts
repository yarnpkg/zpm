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

import {applyEdit, getEditPath, isEditApplied, validateEdit}                                                  from './edits';
import type {PlaygroundCheck, PlaygroundFile, PlaygroundStep, PlaygroundTutorial, PlaygroundTutorialManifest} from './types';

// Each tutorial is a folder named `<order>-<id>` holding:
//
//   _tutorial.json   its title, description, checks and initially opened files
//   _tutorial.md     the text shown next to the editor
//   anything else    the project the tutorial starts from
//
// The markdown is split into steps, one per `##` heading; what comes before
// the first one is an introduction that's always shown. Within a step:
//
//   - A `sh` code block is the command the step is about, shown with a button
//     that types it into the terminal. There can only be one: the text before
//     it tells what to do, and the text after it what the command showed,
//     which is only displayed once it has been run (successfully, unless the
//     block is tagged `sh fails`). Tag a shell block `snippet` (e.g.
//     `bash snippet`) to render it as a static code block instead of a
//     runnable command. A command that keeps running until it's
//     stopped (a watcher, an interactive interface) is tagged
//     `sh interactive`: the text before it tells how to stop it, and the step
//     completes once it exits. When the reader has to wait for something to
//     be printed before stopping it, the tag says what:
//     `sh interactive="Watching for file changes"`.
//   - `<!-- check: some-id -->` shows a check from the manifest, which has to
//     pass for the step to complete. That's how a step waits for a file to be
//     edited. A step without a command completes on its checks alone, and
//     what follows the last one is what's displayed afterwards.
//   - `diff` code blocks show the change to make, with the lines around it
//     for context. The language of the file can follow for it to be
//     highlighted (`diff json`).
//   - `[label](file:some/path)` links open that file in the editor.
//
// A check describes an edit to a file (see PlaygroundEdit): setting a key of
// a JSON or YAML file, replacing a line, adding lines. That description is
// what tells whether the user made the change, and what makes it for them
// when they click the check.
const manifestName = `_tutorial.json`;
const contentName = `_tutorial.md`;

const shellLanguages = new Set([`bash`, `sh`, `shell`]);
const highlightLanguages = [`bash`, `javascript`, `json`, `powershell`, `typescript`, `yaml`];

const cssVarsTheme = createCssVariablesTheme({
  name: `css-variables`,
  variablePrefix: `--shiki-`,
  variableDefaults: {},
  fontStyle: true,
});

type LoadPlaygroundTutorialsOptions = {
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

const editKinds = [`set`, `unset`, `replace`, `add`] as const;

function assertCheck(folder: string, value: unknown): asserts value is PlaygroundCheck {
  const check = (typeof value === `object` && value !== null ? value : {}) as Record<string, unknown>;

  if (typeof check.id !== `string` || !/^[\w-]+$/.test(check.id))
    throw new Error(`${folder}/${manifestName}: every check must define an "id"`);

  if (typeof check.label !== `string` || check.label.length === 0)
    throw new Error(`${folder}/${manifestName}: check "${check.id}" must define a non-empty "label"`);

  const kinds = editKinds.filter(kind => typeof check[kind] === `object` && check[kind] !== null);

  if (kinds.length !== 1)
    throw new Error(`${folder}/${manifestName}: check "${check.id}" must define exactly one of ${editKinds.map(kind => `"${kind}"`).join(`, `)}`);

  if (!isRelativePath((check[kinds[0]] as Record<string, unknown>).path))
    throw new Error(`${folder}/${manifestName}: check "${check.id}" must apply to a "path" relative to the project`);

  const problem = validateEdit(check as PlaygroundCheck);

  if (problem !== null) {
    throw new Error(`${folder}/${manifestName}: check "${check.id}": ${problem}`);
  }
}

/**
 * Checks are edits the user makes on top of the files the tutorial starts
 * with; when that's the case of the file, we can tell right away whether
 * the edit makes sense.
 */
function assertChecksApply(folder: string, checks: Array<PlaygroundCheck>, files: Array<PlaygroundFile>) {
  for (const check of checks) {
    const file = files.find(file => file.path === getEditPath(check));
    if (!file)
      continue;

    if (isEditApplied(file.content, check))
      throw new Error(`${folder}/${manifestName}: the edit of check "${check.id}" is already part of ${file.path}`);

    const edited = applyEdit(file.content, check);

    if (edited === null || !isEditApplied(edited, check)) {
      throw new Error(`${folder}/${manifestName}: the edit of check "${check.id}" can't be made to ${file.path}`);
    }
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

  if (manifest.init !== undefined && typeof manifest.init !== `boolean`)
    throw new Error(`${folder}/${manifestName} "init" must be a boolean when set`);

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

function applyPlaceholders(content: string, {yarnVersion}: LoadPlaygroundTutorialsOptions) {
  return content.replaceAll(`{{YARN_VERSION}}`, yarnVersion);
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

const diffKinds: Record<string, string> = {
  '+': `add`,
  '-': `remove`,
};

/**
 * Renders a diff as a snippet whose lines are marked as added, removed, or
 * there for context, optionally highlighted as the language of the file.
 */
function renderDiff(highlighter: Awaited<ReturnType<typeof createHighlighter>>, source: string, language: string): HastNode {
  const sourceLines = source.split(`\n`);
  const kinds = sourceLines.map(line => diffKinds[line[0]] ?? `context`);
  const content = sourceLines.map(line => line.slice(1));

  let lines: Array<HastNode> = content.map(line => element(`span`, {}, [{type: `text`, value: line}]));

  if (highlightLanguages.includes(language)) {
    const highlighted = highlighter.codeToHast(content.join(`\n`), {lang: language, theme: `css-variables`}) as unknown as HastNode;

    const highlightedLines = highlighted.children
      ?.find(child => child.tagName === `pre`)?.children
      ?.find(child => child.tagName === `code`)?.children
      ?.filter(child => child.tagName === `span`);

    if (highlightedLines?.length === content.length) {
      lines = highlightedLines;
    }
  }

  for (const [index, line] of lines.entries())
    line.properties = {className: [`pg-diff-line`], dataKind: kinds[index]};

  return element(`pre`, {className: [`pg-snippet`, `pg-diff`]}, [element(`code`, {}, lines)]);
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

      const meta = code.data?.meta ?? ``;
      const isSnippet = meta.split(/\s+/).includes(`snippet`);

      if (language && shellLanguages.has(language) && !isSnippet) {
        const interactive = meta.match(/(?:^|\s)interactive(?:="([^"]*)")?(?=\s|$)/);
        const mayFail = meta.replace(interactive?.[0] ?? ``, ``).split(/\s+/).includes(`fails`);

        // Only a marker: commands are displayed by the tutorial pane.
        parent.children![index] = element(`div`, {className: [`pg-command`], dataInteractive: interactive ? interactive[1] ?? `` : undefined, dataMayFail: mayFail ? `` : undefined, dataLine: source}, []);
      } else if (language === `diff`) {
        parent.children![index] = renderDiff(highlighter, source, meta.trim());
      } else {
        const highlightLang = language && shellLanguages.has(language) ? `bash` : language;

        if (highlightLang && highlightLanguages.includes(highlightLang)) {
          const highlighted = highlighter.codeToHast(source, {lang: highlightLang, theme: `css-variables`}) as unknown as HastNode;
          const pre = highlighted.children?.find(child => child.tagName === `pre`);

          if (pre) {
            pre.properties = {className: [`pg-snippet`]};
            parent.children![index] = pre;
          }
        } else {
          node.properties = {className: [`pg-snippet`]};
        }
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

      // The page toggles `data-passed` on those as the project changes, and
      // makes the edit when they're clicked.
      node.type = `playgroundCheck`;
      node.data = {
        hName: `button`,
        hProperties: {type: `button`, className: [`pg-check`], dataCheck: id, title: `Make this change for me`},
        hChildren: [
          element(`span`, {className: [`pg-check-marker`], ariaHidden: `true`}, []),
          element(`span`, {className: [`pg-check-label`]}, [{type: `text`, value: check.label}]),
        ],
      };
    });
  };
}

function hasClass(node: HastNode, className: string) {
  return ((node.properties?.className ?? []) as Array<string>).includes(className);
}

async function renderContent(folder: string, markdown: string, checks: Array<PlaygroundCheck>): Promise<{intro: string, steps: Array<PlaygroundStep>}> {
  const highlighter = await getHighlighter();

  const processor = unified()
    .use(remarkParse)
    .use(remarkGfm)
    .use(() => remarkChecks(folder, checks))
    .use(remarkRehype)
    .use(() => rehypePlayground(highlighter) as any)
    .use(rehypeStringify);

  const tree = await processor.run(processor.parse(markdown)) as unknown as HastNode;

  const stringify = (nodes: Array<HastNode>) => {
    return nodes.some(node => node.type === `element`)
      ? processor.stringify({type: `root`, children: nodes} as any).trim()
      : ``;
  };

  const fail = (message: string): never => {
    throw new Error(`${folder}/${contentName}: ${message}`);
  };

  const sections: Array<{nodes: Array<HastNode>, title: string | null}> = [{nodes: [], title: null}];

  for (const node of tree.children ?? []) {
    if (node.tagName === `h2`) {
      sections.push({nodes: [], title: textOf(node)});
    } else {
      sections[sections.length - 1].nodes.push(node);
    }
  }

  const [introduction, ...stepSections] = sections;

  if (introduction.nodes.some(node => hasClass(node, `pg-command`) || hasClass(node, `pg-check`)))
    fail(`commands and checks must be part of a step (a "##" section)`);

  const steps = stepSections.map(({nodes, title}): PlaygroundStep => {
    const commandIndexes = nodes.flatMap((node, index) => hasClass(node, `pg-command`) ? [index] : []);
    const checkIndexes = nodes.flatMap((node, index) => hasClass(node, `pg-check`) ? [index] : []);

    if (commandIndexes.length > 1)
      fail(`the step "${title}" has several commands; give each of them its own step`);

    if (commandIndexes.length === 0 && checkIndexes.length === 0)
      fail(`the step "${title}" has neither a command nor a check, so nothing would complete it`);

    const [commandIndex] = commandIndexes;

    if (commandIndex !== undefined && checkIndexes.some(index => index > commandIndex))
      fail(`the checks of the step "${title}" must come before its command`);

    // What completes the step: its command, or else its last check (which
    // is displayed with what leads to it).
    const leadEnd = commandIndex ?? checkIndexes[checkIndexes.length - 1] + 1;
    const outcomeStart = commandIndex !== undefined ? commandIndex + 1 : leadEnd;

    let command: PlaygroundStep[`command`] = null;

    if (commandIndex !== undefined) {
      const {dataInteractive, dataLine, dataMayFail} = nodes[commandIndex].properties!;

      if ((dataLine as string).includes(`\n`))
        fail(`commands must fit on a single line ("${dataLine}")`);

      const interactive = dataInteractive !== undefined
        ? {until: (dataInteractive as string) || null}
        : null;

      command = {interactive, line: dataLine as string, mayFail: dataMayFail !== undefined};
    }

    return {
      checks: checkIndexes.map(index => nodes[index].properties!.dataCheck as string),
      command,
      lead: stringify(nodes.slice(0, leadEnd)),
      outcome: stringify(nodes.slice(outcomeStart)),
      title: title!,
    };
  });

  const usedChecks = new Set(steps.flatMap(step => step.checks));

  for (const check of checks) {
    if (!usedChecks.has(check.id)) {
      throw new Error(`${folder}/${manifestName} defines the check "${check.id}", which ${contentName} never refers to`);
    }
  }

  return {intro: stringify(introduction.nodes), steps};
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

  assertChecksApply(folder, manifest.checks ?? [], files);

  const {intro, steps} = await renderContent(folder, content, manifest.checks ?? []);

  return {
    checks: manifest.checks ?? [],
    description: manifest.description,
    files,
    id: folder.replace(/^\d+-/, ``),
    init: manifest.init ?? true,
    intro,
    open: manifest.open ?? [],
    steps,
    title: manifest.title,
  };
}

function createBrokenTutorial(folder: string, error: unknown): PlaygroundTutorial {
  return {
    checks: [],
    description: `This tutorial failed to load.`,
    files: [{content: `{\n  "name": "broken"\n}\n`, path: `package.json`}],
    id: folder.replace(/^\d+-/, ``),
    init: true,
    intro: ``,
    open: [],
    steps: [],
    title: `Failed to load: ${error instanceof Error ? error.message : String(error)}`,
  };
}

export async function loadPlaygroundTutorials(options: LoadPlaygroundTutorialsOptions): Promise<Array<PlaygroundTutorial>> {
  const tutorialsPath = await resolveTutorialsPath();

  const folders = (await readdir(tutorialsPath, {withFileTypes: true}))
    .filter(dirent => dirent.isDirectory())
    .map(dirent => dirent.name)
    .sort(compareNames);

  return await Promise.all(folders.map(async folder => {
    try {
      return await loadTutorial(tutorialsPath, folder, options);
    } catch (error) {
      // A tutorial that doesn't load fails the build; while writing one,
      // the others are better left usable.
      if (!import.meta.env.DEV)
        throw error;

      return createBrokenTutorial(folder, error);
    }
  }));
}

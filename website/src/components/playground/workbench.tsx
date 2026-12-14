import {useEffect, useRef, useState} from 'react';

import {OctIcon}                     from '../package/icons';
import type {IconData}               from '../package/types';

import type {BootStage}              from './runtime';

/*
  What the workbenches of the website share: the playground, and the files
  view of the package pages. Both are laid out by playground.css.
*/

export const NARROW_QUERY = `(max-width: 960px)`;

export const LANGUAGE_LABELS: Record<string, string> = {
  css: `CSS`,
  html: `HTML`,
  javascript: `JavaScript`,
  json: `JSON`,
  markdown: `Markdown`,
  plaintext: `Plain Text`,
  shell: `Shell Script`,
  typescript: `TypeScript`,
  yaml: `YAML`,
};

export function describeStage(stage: BootStage) {
  switch (stage.kind) {
    case `download`:
      return stage.ratio === null ? `Downloading Yarn…` : `Downloading Yarn… ${Math.round(stage.ratio * 100)}%`;

    case `setup`:
      return `Starting the sandbox…`;

    case `ready`:
      return `Sandbox ready`;

    default:
      return `Sandbox failed to start`;
  }
}

/** Defines the `playground-dark` and `playground-light` themes of the editor. */
export function setupMonaco(monaco: any) {
  monaco.editor.defineTheme(`playground-dark`, {
    base: `vs-dark`,
    inherit: true,
    rules: [
      {token: `comment`, foreground: `6872a0`},
      {token: `keyword`, foreground: `c4a0f5`},
      {token: `string`, foreground: `a0dbb0`},
      {token: `number`, foreground: `d4c080`},
      {token: `type`, foreground: `90c8e8`},
      {token: `function`, foreground: `90c8e8`},
    ],
    colors: {
      'editor.background': `#00000000`,
      'editor.foreground': `#d6daf5`,
      'editor.lineHighlightBackground': `#ffffff08`,
      'editorLineNumber.foreground': `#6872a0`,
      'editorLineNumber.activeForeground': `#a8b0d4`,
      'editor.selectionBackground': `#7dd3fc44`,
      'editor.inactiveSelectionBackground': `#ffffff0d`,
      'editorIndentGuide.background': `#ffffff0a`,
      'editorIndentGuide.activeBackground': `#ffffff18`,
      'scrollbarSlider.background': `#a8b0d428`,
      'scrollbarSlider.hoverBackground': `#a8b0d440`,
    },
  });

  // The colors of the site's light syntax tokens, on the --pg-editor of the
  // light theme (the editor itself is transparent).
  monaco.editor.defineTheme(`playground-light`, {
    base: `vs`,
    inherit: true,
    rules: [
      {token: `comment`, foreground: `646e94`},
      {token: `keyword`, foreground: `6731a8`},
      {token: `string`, foreground: `286840`},
      {token: `string.key.json`, foreground: `00648e`},
      {token: `string.value.json`, foreground: `286840`},
      {token: `number`, foreground: `885510`},
      {token: `type`, foreground: `205878`},
      {token: `function`, foreground: `205878`},
    ],
    colors: {
      'editor.background': `#00000000`,
      'editor.foreground': `#0c1030`,
      'editor.lineHighlightBackground': `#0c103008`,
      'editorLineNumber.foreground': `#6b7494`,
      'editorLineNumber.activeForeground': `#252d50`,
      'editor.selectionBackground': `#2763d733`,
      'editor.inactiveSelectionBackground': `#0c103012`,
      'editorIndentGuide.background': `#0c103010`,
      'editorIndentGuide.activeBackground': `#0c103020`,
      'editorBracketHighlight.foreground1': `#6731a8`,
      'editorBracketHighlight.foreground2': `#00648e`,
      'editorBracketHighlight.foreground3': `#885510`,
      'scrollbarSlider.background': `#0c103018`,
      'scrollbarSlider.hoverBackground': `#0c103028`,
    },
  });

  // The editor only sees the files that are opened, so anything relying on
  // the rest of the project (such as imports) would be reported as broken.
  for (const defaults of [monaco.languages.typescript?.typescriptDefaults, monaco.languages.typescript?.javascriptDefaults]) {
    defaults?.setDiagnosticsOptions({noSemanticValidation: true});
  }
}

export function useMediaQuery(query: string) {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);

  useEffect(() => {
    const media = window.matchMedia(query);
    const update = () => setMatches(media.matches);

    update();
    media.addEventListener(`change`, update);

    return () => media.removeEventListener(`change`, update);
  }, [query]);

  return matches;
}

/**
 * Returns the props of a separator that resizes a pane when dragged.
 * `direction` is 1 when dragging towards the bottom/right grows the pane.
 */
export function useResizer({axis, direction, max, min, onChange, value}: {
  axis: `x` | `y`;
  direction: 1 | -1;
  max: number;
  min: number;
  onChange: (value: number) => void;
  value: number;
}) {
  const startRef = useRef<{position: number, value: number} | null>(null);

  return {
    role: `separator`,
    'aria-orientation': axis === `x` ? `vertical` as const : `horizontal` as const,
    className: `pg-resizer`,
    'data-axis': axis,

    onPointerDown: (event: React.PointerEvent<HTMLDivElement>) => {
      event.preventDefault();
      event.currentTarget.setPointerCapture(event.pointerId);

      startRef.current = {position: axis === `x` ? event.clientX : event.clientY, value};
    },

    onPointerMove: (event: React.PointerEvent<HTMLDivElement>) => {
      const start = startRef.current;
      if (!start)
        return;

      const delta = (axis === `x` ? event.clientX : event.clientY) - start.position;
      onChange(Math.min(max, Math.max(min, start.value + delta * direction)));
    },

    onPointerUp: () => {
      startRef.current = null;
    },
  };
}

export function IconButton({active, icon, label, onClick, size = 16}: {
  active?: boolean;
  icon: IconData;
  label: string;
  onClick: () => void;
  size?: number;
}) {
  return (
    <button type={`button`} className={`pg-icon-button`} aria-label={label} aria-pressed={active} title={label} onClick={onClick}>
      <OctIcon icon={icon} size={size} />
    </button>
  );
}

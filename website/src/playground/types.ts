export type PlaygroundFile = {
  content: string;
  path: string;
};

/**
 * A condition on the project folder, checked live while the user works. Every
 * path is relative to the project root.
 */
export type PlaygroundCheck = {label: string} & (
  | {exists: string}
  | {missing: string}
  | {contains: {path: string, text: string}}
  | {lacks: {path: string, text: string}}
);

export type PlaygroundTutorialManifest = {
  /** Goals shown as a checklist; the tutorial completes once they all pass. */
  checks?: Array<PlaygroundCheck>;
  description: string;
  /** Files opened in the editor when the tutorial starts. */
  open?: Array<string>;
  title: string;
};

export type PlaygroundTutorial = {
  checks: Array<PlaygroundCheck>;
  description: string;
  files: Array<PlaygroundFile>;
  /** The tutorial text, rendered from `_tutorial.md`. */
  html: string;
  id: string;
  open: Array<string>;
  title: string;
};

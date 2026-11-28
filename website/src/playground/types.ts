export type PlaygroundFile = {
  content: string;
  path: string;
};

/**
 * A condition on the project folder, checked live while the user works. Every
 * path is relative to the project root.
 */
export type PlaygroundCheck = {id: string, label: string} & (
  | {exists: string}
  | {missing: string}
  | {contains: {path: string, text: string}}
  | {lacks: {path: string, text: string}}
);

export type PlaygroundTutorialManifest = {
  /** Conditions the tutorial text refers to, to wait for an edit to be made. */
  checks?: Array<PlaygroundCheck>;
  description: string;
  /** Files opened in the editor when the tutorial starts. */
  open?: Array<string>;
  title: string;
};

/**
 * A tutorial is revealed one step at a time: each step ends with something to
 * do, and the next one only shows up once that's done.
 */
export type PlaygroundStep = {
  /**
   * The command that completes the step once run in the terminal. Steps
   * without one complete as soon as their checks pass.
   */
  command: {
    line: string;
    /** Whether the command is meant to fail; by default it has to succeed. */
    mayFail: boolean;
  } | null;
  /** Ids of the checks that must pass (by the time the command is run, if any). */
  checks: Array<string>;
  html: string;
};

export type PlaygroundTutorial = {
  checks: Array<PlaygroundCheck>;
  description: string;
  files: Array<PlaygroundFile>;
  id: string;
  open: Array<string>;
  /** The tutorial text, rendered from `_tutorial.md`. */
  steps: Array<PlaygroundStep>;
  title: string;
};

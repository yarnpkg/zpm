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
 * A tutorial is a list of steps, each built around the one thing it asks for:
 * most of the time a command to run, sometimes only an edit to make. The next
 * step only opens once that's done.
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
  /** What to do and why, as html. */
  lead: string;
  /** What the step showed, as html; only displayed once it's completed. */
  outcome: string;
  title: string;
};

export type PlaygroundTutorial = {
  checks: Array<PlaygroundCheck>;
  description: string;
  files: Array<PlaygroundFile>;
  id: string;
  /** What `_tutorial.md` says before its first step, as html. */
  intro: string;
  open: Array<string>;
  /** The steps `_tutorial.md` is made of. */
  steps: Array<PlaygroundStep>;
  title: string;
};

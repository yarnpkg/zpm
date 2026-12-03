export type PlaygroundFile = {
  content: string;
  path: string;
};

/**
 * A change a tutorial asks the user to make to a file of the project. Paths
 * are relative to the project root.
 */
export type PlaygroundEdit =
  /** Gives a value to a key of a JSON or YAML file, which must remain valid. */
  | {set: {path: string, key: Array<string>, value: unknown}}
  /** Removes a key from a JSON or YAML file. */
  | {unset: {path: string, key: Array<string>}}
  /** Replaces a line of a file by another. */
  | {replace: {path: string, line: string, with: string}}
  /** Adds lines to a file: after a given line, or else at its end. */
  | {add: {path: string, text: string, after?: string}};

/**
 * An edit the tutorial waits for, checked live while the user works; they
 * can also ask for it to be made for them.
 */
export type PlaygroundCheck = {id: string, label: string} & PlaygroundEdit;

export type PlaygroundTutorialManifest = {
  /** The edits the tutorial text refers to, to wait for them to be made. */
  checks?: Array<PlaygroundCheck>;
  description: string;
  /** Whether the sandbox runs `yarn init` before starting the tutorial; defaults to true. */
  init?: boolean;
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
    /**
     * Set for a command that keeps running until the reader stops it (a
     * watcher, an interactive interface), which fast-forwarding does on their
     * behalf with Ctrl+C: once the command printed `until`, when the text
     * tells the reader to wait for it, or else once it settled.
     */
    interactive: {until: string | null} | null;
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
  /** Whether the sandbox runs `yarn init` before starting the tutorial. */
  init: boolean;
  /** What `_tutorial.md` says before its first step, as html. */
  intro: string;
  open: Array<string>;
  /** The steps `_tutorial.md` is made of. */
  steps: Array<PlaygroundStep>;
  title: string;
};

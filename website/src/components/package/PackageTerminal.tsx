import {forwardRef, useCallback, useEffect, useImperativeHandle, useRef, useState} from 'react';

import {PlaygroundTerminal}                                                        from '../playground/PlaygroundTerminal';
import type {PlaygroundTerminalHandle}                                             from '../playground/PlaygroundTerminal';
import {createPlaygroundRuntime}                                                   from '../playground/runtime';
import type {BootStage}                                                            from '../playground/runtime';
import {formatPlaygroundYarn}                                                      from '../playground/yarn';
import type {PlaygroundYarn}                                                       from '../playground/yarn';

export type PackageTerminalHandle = Pick<PlaygroundTerminalHandle, `focus` | `restart`>;

interface Props {
  /**
   * Typed into the terminal when it starts, one after the other: each once
   * the previous one succeeded. The last one may keep running (a REPL).
   */
  setup: Array<string>;
  yarn: PlaygroundYarn;
  onStage: (stage: BootStage) => void;
  onYarnLabel: (label: string) => void;
}

/** The shell reports a command with its arguments, quotes gone (see createCommandWrapper). */
function normalizeCommand(line: string) {
  return line.trim().split(/\s+/).map(word => word.replace(/^(["'])(.*)\1$/, `$2`)).join(` `);
}

/**
 * A terminal on a sandbox of its own, which starts in an empty project.
 * Loaded on demand: the sandbox is too heavy to be part of the page.
 */
const PackageTerminal = forwardRef<PackageTerminalHandle, Props>(({setup, yarn, onStage, onYarnLabel}, ref) => {
  const terminalRef = useRef<PlaygroundTerminalHandle>(null);

  const [stage, setStage] = useState<BootStage>({kind: `download`, ratio: null});
  const [versionLabel, setVersionLabel] = useState(() => formatPlaygroundYarn(yarn));

  const callbacksRef = useRef({onStage, onYarnLabel});
  callbacksRef.current = {onStage, onYarnLabel};

  const [runtime] = useState(() => {
    const runtime = createPlaygroundRuntime({
      // There's no editor for the files of the sandbox here.
      onOpenFile: () => {},
      onStage: stage => {
        setStage(stage);
        callbacksRef.current.onStage(stage);
      },
      onYarnLabel: label => {
        setVersionLabel(label);
        callbacksRef.current.onYarnLabel(label);
      },
      yarn,
    });

    // The setup creates the project, as a user would.
    runtime.loadProject([], {init: false});

    return runtime;
  });

  useEffect(() => {
    runtime.start();

    return () => runtime.dispose();
  }, [runtime]);

  // The setup is the one the terminal was opened with; looking at another
  // version afterwards doesn't install it behind the user's back.
  const setupRef = useRef(setup);
  const stepRef = useRef(0);

  useEffect(() => {
    const first = setupRef.current[0];
    if (first) {
      terminalRef.current?.run(first);
    }
  }, []);

  const handleCommand = useCallback((line: string, exitCode: number) => {
    const steps = setupRef.current;
    const step = stepRef.current;

    if (step >= steps.length || normalizeCommand(line) !== normalizeCommand(steps[step]))
      return;

    // A failure is left for the user to look at.
    stepRef.current = exitCode === 0 ? step + 1 : steps.length;

    // Typed once the shell printed its prompt again.
    if (exitCode === 0 && step + 1 < steps.length) {
      terminalRef.current?.run(steps[step + 1], {settle: true});
    }
  }, []);

  useImperativeHandle(ref, () => ({
    focus() {
      terminalRef.current?.focus();
    },

    restart() {
      // What's left of the setup is the user's to run in the new shell.
      stepRef.current = setupRef.current.length;
      terminalRef.current?.restart();
    },
  }), []);

  return (
    <PlaygroundTerminal ref={terminalRef} runtime={runtime} stage={stage} versionLabel={versionLabel} onCommand={handleCommand}/>
  );
});

export default PackageTerminal;

import {memo, useEffect, useMemo, useRef, useState} from 'react';

import type {PlaygroundStep, PlaygroundTutorial}    from '../../playground/types';
import {OctIcon}                                    from '../package/icons';

import type {PlaygroundIcons}                       from './icons';

interface Props {
  /** Whether steps can be done on behalf of the user right now. */
  canFastForward: boolean;
  /** Whether each check of the tutorial currently passes, by id. */
  checkResults: Record<string, boolean>;
  /** How many steps were completed; the next one is the one being worked on. */
  completedSteps: number;
  /** The step being jumped to, while the ones before it are done for the user. */
  fastForwardTarget: number | null;
  icons: PlaygroundIcons;
  /** Called when a check is clicked, for its edit to be made. */
  onApplyCheck: (id: string) => void;
  /** Asks for the steps before the given one to be done, or (null) for that to stop. */
  onFastForward: (index: number | null) => void;
  onNext: (() => void) | null;
  onOpenFile: (path: string) => void;
  onPrevious: (() => void) | null;
  onRunCommand: (command: string) => void;
  onSkipStep: () => void;
  tutorial: PlaygroundTutorial;
}

/**
 * How much of a completed step is displayed: only its name, what it showed,
 * or everything including its instructions.
 */
type DoneView = `collapsed` | `summary` | `full`;

/**
 * The text of a tutorial is static html. The object it's passed through is
 * kept stable, as React would otherwise write it again on every render,
 * undoing what was changed in it (the state of its checks).
 */
const Prose = memo(({className, html}: {className: string, html: string}) => {
  const content = useMemo(() => ({__html: html}), [html]);

  return <div className={`pg-prose ${className}`} dangerouslySetInnerHTML={content} />;
});

function DoneStep({icons, isSkipped, onToggle, step, view}: {icons: PlaygroundIcons, isSkipped: boolean, onToggle: () => void, step: PlaygroundStep, view: DoneView}) {
  const status = isSkipped
    ? `Skipped`
    : step.command?.mayFail
      ? `Failed, as expected`
      : `Ran`;

  return (
    <>
      <button type={`button`} className={`pg-card-toggle`} aria-expanded={view === `full`} onClick={onToggle}>
        <span className={`pg-card-marker`} data-kind={isSkipped ? `skipped` : `done`}>
          <OctIcon icon={isSkipped ? icons.skip : icons.check} size={11} />
          <span className={`pg-visually-hidden`}>{isSkipped ? `Skipped:` : `Done:`}</span>
        </span>

        {view === `collapsed` && step.command && (
          <code className={`pg-card-command-name`}>{step.command.line}</code>
        )}

        <span className={`pg-card-title`}>{step.title}</span>

        <OctIcon icon={view === `full` ? icons.chevronDown : icons.chevronRight} size={12} className={`pg-card-chevron`} />
      </button>

      {view !== `collapsed` && (
        <div className={`pg-card-body`}>
          {view === `full` && step.lead && (
            <Prose className={`pg-card-lead`} html={step.lead} />
          )}

          {step.command && (
            <div className={`pg-command-done`}>
              <code>{step.command.line}</code>
              <span data-status={isSkipped ? `skipped` : step.command.mayFail ? `failed` : `ran`}>{status}</span>
            </div>
          )}

          {step.outcome && (
            <>
              <p className={`pg-card-label`}>{isSkipped ? `What it would have shown` : `What happened`}</p>
              <Prose className={`pg-card-outcome`} html={step.outcome} />
            </>
          )}
        </div>
      )}
    </>
  );
}

function CurrentStep({hasPendingChecks, icons, isFastForwarding, number, onRunCommand, onSkipStep, onStopFastForward, step}: {hasPendingChecks: boolean, icons: PlaygroundIcons, isFastForwarding: boolean, number: number, onRunCommand: (command: string) => void, onSkipStep: () => void, onStopFastForward: () => void, step: PlaygroundStep}) {
  const {command} = step;

  const hint = command
    ? command.interactive
      ? `It keeps running until you stop it, as described above.`
      : hasPendingChecks
        ? `Make the change above, then run the command.`
        : command.mayFail
          ? `This one is expected to fail. Run it here, or type it in the terminal.`
          : `Run it here, or type it in the terminal.`
    : `Make the change above to continue.`;

  return (
    <>
      <div className={`pg-card-header`}>
        <span className={`pg-card-number`} aria-hidden={`true`}>{number}</span>
        <h2 className={`pg-card-title`}>{step.title}</h2>
      </div>

      {step.lead && (
        <Prose className={`pg-card-lead`} html={step.lead} />
      )}

      {command && (
        <div className={`pg-command`}>
          <pre><code>{command.line}</code></pre>
          <button type={`button`} className={`pg-command-run`} title={`Run in the terminal`} disabled={isFastForwarding} onClick={() => onRunCommand(command.line)}>
            <OctIcon icon={icons.play} size={12} />
            Run
          </button>
        </div>
      )}

      {isFastForwarding ? (
        <p className={`pg-step-hint`} role={`status`}>
          Doing this step for you…
          <button type={`button`} className={`pg-step-skip`} onClick={onStopFastForward}>
            Stop
          </button>
        </p>
      ) : (
        <p className={`pg-step-hint`}>
          {hint}
          <button type={`button`} className={`pg-step-skip`} onClick={onSkipStep}>
            Skip this step
          </button>
        </p>
      )}
    </>
  );
}

/**
 * Shows a tutorial as a list of steps, each built around the command it asks
 * for. The parent is expected to mount a new pane for each tutorial.
 */
export function TutorialPane({canFastForward, checkResults, completedSteps, fastForwardTarget, icons, onApplyCheck, onFastForward, onNext, onOpenFile, onPrevious, onRunCommand, onSkipStep, tutorial}: Props) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const focusedStepRef = useRef<HTMLLIElement>(null);

  const {steps} = tutorial;

  const doneCount = Math.min(completedSteps, steps.length);
  const isCompleted = steps.length > 0 && doneCount === steps.length;

  // The step the pane scrolls to: the one to work on or, once they're all
  // done, the last of them.
  const focusedIndex = Math.min(doneCount, steps.length - 1);

  const [skippedSteps, setSkippedSteps] = useState<ReadonlySet<number>>(() => new Set());
  const [chosenViews, setChosenViews] = useState<Record<number, DoneView>>({});

  // The step that was just completed shows what it led to, the others fold
  // down to a line; both can be unfolded to read them again.
  const getView = (index: number): DoneView => {
    return chosenViews[index] ?? (index === doneCount - 1 && steps[index].outcome ? `summary` : `collapsed`);
  };

  const toggleView = (index: number) => {
    setChosenViews({...chosenViews, [index]: getView(index) === `full` ? `collapsed` : `full`});
  };

  const previousDoneCountRef = useRef(doneCount);

  useEffect(() => {
    const previousDoneCount = previousDoneCountRef.current;
    previousDoneCountRef.current = doneCount;

    const container = scrollRef.current;
    if (!container || previousDoneCount === doneCount)
      return;

    if (doneCount < previousDoneCount) {
      // The tutorial was started over.
      setSkippedSteps(new Set());
      setChosenViews({});

      container.scrollTo({top: 0});
    } else if (focusedStepRef.current) {
      // The step to work on next is brought to the top of the pane.
      container.scrollTo({behavior: `smooth`, top: focusedStepRef.current.offsetTop - 12});
    }
  }, [doneCount]);

  // The text is static html; the checks it shows are kept in sync here.
  useEffect(() => {
    for (const element of scrollRef.current?.querySelectorAll<HTMLElement>(`[data-check]`) ?? []) {
      element.toggleAttribute(`data-passed`, checkResults[element.dataset.check!] === true);
    }
  }, [checkResults, chosenViews, doneCount]);

  // Same for its checks and file links, wired through delegation.
  const handleContentClick = (event: React.MouseEvent<HTMLElement>) => {
    const check = (event.target as HTMLElement).closest<HTMLElement>(`[data-check]`);

    if (check) {
      onApplyCheck(check.dataset.check!);
      return;
    }

    const fileLink = (event.target as HTMLElement).closest<HTMLElement>(`[data-open]`);

    if (fileLink) {
      event.preventDefault();
      onOpenFile(fileLink.dataset.open!);
    }
  };

  const handleSkipStep = () => {
    setSkippedSteps(new Set(skippedSteps).add(doneCount));
    onSkipStep();
  };

  return (
    <div ref={scrollRef} className={`pg-tutorial-scroll`}>
      <article className={`pg-tutorial-article`} onClick={handleContentClick}>
        <h1 className={`pg-tutorial-title`}>{tutorial.title}</h1>

        {steps.length > 0 && (
          <div className={`pg-progress`}>
            <div className={`pg-progress-track`} role={`progressbar`} aria-label={`Steps completed`} aria-valuemin={0} aria-valuemax={steps.length} aria-valuenow={doneCount}>
              <div className={`pg-progress-fill`} style={{width: `${(doneCount / steps.length) * 100}%`}} />
            </div>
            <p className={`pg-progress-label`}>{doneCount} of {steps.length} steps done</p>
          </div>
        )}

        {tutorial.intro && (
          <Prose className={`pg-tutorial-intro`} html={tutorial.intro} />
        )}

        <ol className={`pg-cards`}>
          {steps.map((step, index) => {
            if (index < doneCount) {
              const view = getView(index);

              return (
                <li key={index} ref={index === focusedIndex ? focusedStepRef : undefined} className={`pg-card`} data-state={`done`} data-view={view}>
                  <DoneStep
                    icons={icons}
                    isSkipped={skippedSteps.has(index)}
                    step={step}
                    view={view}
                    onToggle={() => toggleView(index)}
                  />
                </li>
              );
            }

            if (index === doneCount) {
              return (
                <li key={index} ref={index === focusedIndex ? focusedStepRef : undefined} className={`pg-card`} data-state={`current`}>
                  <CurrentStep
                    hasPendingChecks={step.checks.some(id => !checkResults[id])}
                    icons={icons}
                    isFastForwarding={fastForwardTarget !== null}
                    number={index + 1}
                    step={step}
                    onRunCommand={onRunCommand}
                    onSkipStep={handleSkipStep}
                    onStopFastForward={() => onFastForward(null)}
                  />
                </li>
              );
            }

            return (
              <li key={index} className={`pg-card`} data-state={`upcoming`}>
                <button
                  type={`button`}
                  className={`pg-card-jump`}
                  title={`Jump to this step: the ones before it are done for you`}
                  disabled={!canFastForward || fastForwardTarget !== null}
                  onClick={() => onFastForward(index)}
                >
                  <span className={`pg-card-number`} aria-hidden={`true`}>{index + 1}</span>
                  <span className={`pg-card-title`}>{step.title}</span>
                  <span className={`pg-card-jump-hint`} data-active={index === fastForwardTarget || undefined}>
                    <span className={`pg-card-jump-label`}>{index === fastForwardTarget ? `Jumping here…` : `Jump here`}</span>
                    <OctIcon icon={icons.chevronRight} size={12} />
                  </span>
                </button>
              </li>
            );
          })}
        </ol>

        {isCompleted && (
          <p className={`pg-tutorial-done`} role={`status`}>
            <OctIcon icon={icons.check} size={14} />
            {onNext ? `All done — on to the next one!` : `All done — you've reached the end!`}
          </p>
        )}

        <nav className={`pg-tutorial-nav`} aria-label={`Tutorial navigation`}>
          <button type={`button`} className={`pg-button`} disabled={!onPrevious} onClick={onPrevious ?? undefined}>
            <OctIcon icon={icons.arrowLeft} size={14} />
            Previous
          </button>

          <button type={`button`} className={`pg-button`} data-primary={isCompleted || steps.length === 0 || undefined} disabled={!onNext} onClick={onNext ?? undefined}>
            Next
            <OctIcon icon={icons.arrowRight} size={14} />
          </button>
        </nav>
      </article>
    </div>
  );
}

import {forwardRef, useEffect, useMemo, useRef} from 'react';

import type {PlaygroundTutorial}                from '../../playground/types';
import {OctIcon}                                from '../package/icons';

import type {PlaygroundIcons}                   from './icons';

interface Props {
  /** Whether each check of the tutorial currently passes, by id. */
  checkResults: Record<string, boolean>;
  /** How many steps were completed; the next one is the one being worked on. */
  completedSteps: number;
  icons: PlaygroundIcons;
  onNext: (() => void) | null;
  onOpenFile: (path: string) => void;
  onPrevious: (() => void) | null;
  onRunCommand: (command: string) => void;
  onSkipStep: () => void;
  tutorial: PlaygroundTutorial;
}

/**
 * The text of a step is static html. The object it's passed through is kept
 * stable, as React would otherwise write it again on every render, undoing
 * what was changed in it (the state of its checks) and replacing its buttons
 * under the user's cursor.
 */
const TutorialStep = forwardRef<HTMLElement, {html: string, isCurrent: boolean}>(({html, isCurrent}, ref) => {
  const content = useMemo(() => ({__html: html}), [html]);

  return (
    <section
      ref={ref}
      className={`pg-step pg-prose`}
      data-state={isCurrent ? `current` : `done`}
      dangerouslySetInnerHTML={content}
    />
  );
});

export function TutorialPane({checkResults, completedSteps, icons, onNext, onOpenFile, onPrevious, onRunCommand, onSkipStep, tutorial}: Props) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const currentStepRef = useRef<HTMLElement>(null);

  const isCompleted = completedSteps >= tutorial.steps.length;

  // Steps show up one at a time: everything that was completed, plus the one
  // to work on.
  const currentIndex = Math.min(completedSteps, tutorial.steps.length - 1);
  const currentStep = tutorial.steps[currentIndex];

  const pendingChecks = currentStep.checks.filter(id => !checkResults[id]);

  const previousPositionRef = useRef({index: currentIndex, tutorialId: tutorial.id});

  useEffect(() => {
    const previous = previousPositionRef.current;
    previousPositionRef.current = {index: currentIndex, tutorialId: tutorial.id};

    const container = scrollRef.current;
    if (!container)
      return;

    if (previous.tutorialId !== tutorial.id || currentIndex === 0) {
      container.scrollTo({top: 0});
    } else if (previous.index !== currentIndex && currentStepRef.current) {
      // A step that just got revealed is brought to the top of the pane.
      container.scrollTo({behavior: `smooth`, top: currentStepRef.current.offsetTop - 12});
    }
  }, [currentIndex, tutorial.id]);

  // The steps are static html; the checks they show are kept in sync here.
  useEffect(() => {
    for (const element of scrollRef.current?.querySelectorAll<HTMLElement>(`[data-check]`) ?? []) {
      element.toggleAttribute(`data-passed`, checkResults[element.dataset.check!] === true);
    }
  }, [checkResults, currentIndex, tutorial.id]);

  // Same for their buttons and file links, wired through delegation.
  const handleContentClick = (event: React.MouseEvent<HTMLDivElement>) => {
    const target = event.target as HTMLElement;

    const runButton = target.closest<HTMLElement>(`[data-run]`);
    if (runButton) {
      onRunCommand(runButton.dataset.run!);
      return;
    }

    const fileLink = target.closest<HTMLElement>(`[data-open]`);
    if (fileLink) {
      event.preventDefault();
      onOpenFile(fileLink.dataset.open!);
    }
  };

  const hint = isCompleted
    ? null
    : pendingChecks.length > 0
      ? `Make the change above to continue.`
      : currentStep.command
        ? `Run the command to continue.`
        : null;

  return (
    <div ref={scrollRef} className={`pg-tutorial-scroll`}>
      <article className={`pg-tutorial-article`}>
        <h1 className={`pg-tutorial-title`}>{tutorial.title}</h1>

        <div onClick={handleContentClick}>
          {tutorial.steps.slice(0, currentIndex + 1).map((step, index) => (
            <TutorialStep
              key={`${tutorial.id}/${index}`}
              ref={index === currentIndex ? currentStepRef : undefined}
              html={step.html}
              isCurrent={index === currentIndex}
            />
          ))}
        </div>

        {hint !== null && (
          <p className={`pg-step-hint`}>
            {hint}
            <button type={`button`} className={`pg-step-skip`} onClick={onSkipStep}>
              Skip this step
            </button>
          </p>
        )}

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

          <button type={`button`} className={`pg-button`} data-primary={isCompleted || undefined} disabled={!onNext} onClick={onNext ?? undefined}>
            Next
            <OctIcon icon={icons.arrowRight} size={14} />
          </button>
        </nav>

        {/* Leaves room for the last step to be scrolled to the top. */}
        <div className={`pg-tutorial-spacer`} aria-hidden={`true`} />
      </article>
    </div>
  );
}

import {useEffect, useRef}       from 'react';

import type {PlaygroundTutorial} from '../../playground/types';
import {OctIcon}                 from '../package/icons';

import type {PlaygroundIcons}    from './icons';

interface Props {
  /** One entry per check of the tutorial, in order. */
  checkResults: Array<boolean>;
  icons: PlaygroundIcons;
  index: number;
  isCompleted: boolean;
  onNext: (() => void) | null;
  onOpenFile: (path: string) => void;
  onPrevious: (() => void) | null;
  onRunCommand: (command: string) => void;
  total: number;
  tutorial: PlaygroundTutorial;
}

export function TutorialPane({checkResults, icons, index, isCompleted, onNext, onOpenFile, onPrevious, onRunCommand, total, tutorial}: Props) {
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    scrollRef.current?.scrollTo({top: 0});
  }, [tutorial.id]);

  // The tutorial text is static html; its buttons and file links are wired
  // through delegation.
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

  return (
    <div ref={scrollRef} className={`pg-tutorial-scroll`}>
      <article className={`pg-tutorial-article`}>
        <p className={`pg-tutorial-eyebrow`}>
          Tutorial {index + 1} of {total}
        </p>

        <h1 className={`pg-tutorial-title`}>{tutorial.title}</h1>

        <div
          className={`pg-prose`}
          onClick={handleContentClick}
          dangerouslySetInnerHTML={{__html: tutorial.html}}
        />

        {tutorial.checks.length > 0 && (
          <section className={`pg-goals`} aria-label={`Goals`}>
            <h2 className={`pg-goals-title`}>Goals</h2>

            <ul className={`pg-goals-list`}>
              {tutorial.checks.map((check, checkIndex) => {
                const passed = checkResults[checkIndex] ?? false;

                return (
                  <li key={check.label} className={`pg-goal`} data-passed={passed || undefined}>
                    <span className={`pg-goal-marker`} aria-hidden={`true`}>
                      {passed && <OctIcon icon={icons.check} size={10} />}
                    </span>
                    <span>
                      {check.label}
                      <span className={`pg-visually-hidden`}>{passed ? ` (done)` : ` (to do)`}</span>
                    </span>
                  </li>
                );
              })}
            </ul>
          </section>
        )}

        {isCompleted && tutorial.checks.length > 0 && (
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

          <button type={`button`} className={`pg-button`} data-primary={isCompleted || tutorial.checks.length === 0 || undefined} disabled={!onNext} onClick={onNext ?? undefined}>
            Next
            <OctIcon icon={icons.arrowRight} size={14} />
          </button>
        </nav>
      </article>
    </div>
  );
}

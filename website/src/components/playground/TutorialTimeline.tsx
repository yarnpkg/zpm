import type {PlaygroundTutorial} from '../../playground/types';
import {OctIcon}                 from '../package/icons';

import type {PlaygroundIcons}    from './icons';

interface Props {
  completed: ReadonlySet<string>;
  currentId: string;
  icons: PlaygroundIcons;
  onSelect: (id: string) => void;
  tutorials: Array<PlaygroundTutorial>;
}

export function TutorialTimeline({completed, currentId, icons, onSelect, tutorials}: Props) {
  return (
    <ol className={`pg-timeline`} aria-label={`Tutorials`}>
      {tutorials.map((tutorial, index) => {
        const isCurrent = tutorial.id === currentId;
        const isDone = completed.has(tutorial.id);

        return (
          <li
            key={tutorial.id}
            className={`pg-timeline-step`}
            data-current={isCurrent || undefined}
            data-done={isDone || undefined}
          >
            <button
              type={`button`}
              className={`pg-timeline-button`}
              aria-current={isCurrent ? `step` : undefined}
              onClick={() => onSelect(tutorial.id)}
            >
              <span className={`pg-timeline-marker`} aria-hidden={`true`}>
                {isDone ? <OctIcon icon={icons.check} size={10} /> : index + 1}
              </span>

              <span className={`pg-timeline-text`}>
                <span className={`pg-timeline-title`}>
                  {tutorial.title}
                  {isDone && <span className={`pg-visually-hidden`}> (completed)</span>}
                </span>

                {isCurrent && (
                  <span className={`pg-timeline-description`}>{tutorial.description}</span>
                )}
              </span>
            </button>
          </li>
        );
      })}
    </ol>
  );
}

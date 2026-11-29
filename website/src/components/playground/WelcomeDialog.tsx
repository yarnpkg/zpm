import {useEffect, useRef} from 'react';

interface Props {
  isOpen: boolean;
  onClose: () => void;
  versionLabel: string;
}

/**
 * What the playground is and how to get around it, shown to first-time
 * visitors before they start.
 */
export function WelcomeDialog({isOpen, onClose, versionLabel}: Props) {
  const dialogRef = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog)
      return;

    if (isOpen && !dialog.open) {
      dialog.showModal();
    } else if (!isOpen && dialog.open) {
      dialog.close();
    }
  }, [isOpen]);

  // The dialog itself is only hit when the click lands on its backdrop.
  const handleClick = (event: React.MouseEvent<HTMLDialogElement>) => {
    if (event.target === dialogRef.current) {
      onClose();
    }
  };

  return (
    <dialog ref={dialogRef} className={`pg-welcome`} aria-labelledby={`pg-welcome-title`} onClick={handleClick} onClose={onClose}>
      <div className={`pg-welcome-content`}>
        <h2 id={`pg-welcome-title`} className={`pg-welcome-title`}>Welcome to the Yarn playground</h2>

        <div className={`pg-prose`}>
          <p>
            This playground is a small Linux machine running entirely in this browser tab, with Yarn {versionLabel} installed. Feel free to experiment: nothing here can break anything, and the reset button at the bottom of the activity bar puts a tutorial back in its initial state.
          </p>

          <p>A quick tour before we start:</p>

          <ul>
            <li>
              The <strong>terminal</strong> is a regular shell, opened in the project folder. Commands can be typed there, or started from their <em>Run</em> button.
            </li>
            <li>
              The <strong>file tree</strong> lists the files of the project. Opening one brings up the <strong>editor</strong>, with the terminal moving underneath; the <em>Terminal</em> tab gives it the whole space back.
            </li>
          </ul>
        </div>

        <form method={`dialog`} className={`pg-welcome-actions`}>
          <button type={`submit`} className={`pg-button`} data-primary={true} autoFocus={true}>
            Get started
          </button>
        </form>
      </div>
    </dialog>
  );
}

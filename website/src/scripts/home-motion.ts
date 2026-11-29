/**
 * Interactions of the homepage that need a script: scroll reveals, the
 * pointer-driven effects, and the few animations whose timing matters to the
 * rest of the page.
 *
 * Everything here is an enhancement. Each function bails out when the device
 * or the user's preferences don't call for it, and the page reads the same
 * without any of them.
 */

function prefersReducedMotion() {
  return window.matchMedia(`(prefers-reduced-motion: reduce)`).matches;
}

function hasFinePointer() {
  return window.matchMedia(`(hover: hover) and (pointer: fine)`).matches;
}

// Coalesces bursts of events (pointer moves, mostly) into one call per frame
function perFrame(callback: () => void) {
  let scheduled = false;

  return () => {
    if (scheduled)
      return;

    scheduled = true;

    requestAnimationFrame(() => {
      scheduled = false;
      callback();
    });
  };
}

/**
 * Reveals the `[data-reveal]` elements as they scroll into view. Their hidden
 * state only applies once `data-reveal-ready` is set, which makes this
 * function the single owner of their visibility.
 */
export function initReveals() {
  if (prefersReducedMotion() || !(`IntersectionObserver` in window))
    return;

  // Normalizing the length of the icon strokes lets CSS draw them in
  for (const shape of document.querySelectorAll(`.feature-icon svg > *`))
    shape.setAttribute(`pathLength`, `1`);

  const targets = new Map<Element, Array<Element>>();

  for (const element of document.querySelectorAll(`[data-reveal]`)) {
    // Lines start fully clipped by their mask, which would hide them from
    // the observer as well; the mask is what gets watched instead
    const watched = element.closest(`.headline-line`) ?? element;

    const elements = targets.get(watched) ?? [];
    elements.push(element);
    targets.set(watched, elements);
  }

  const observer = new IntersectionObserver(entries => {
    for (const entry of entries) {
      if (!entry.isIntersecting)
        continue;

      observer.unobserve(entry.target);

      for (const element of targets.get(entry.target) ?? []) {
        element.classList.add(`is-revealed`);
      }
    }
  }, {rootMargin: `0px 0px -8% 0px`, threshold: 0.1});

  document.documentElement.dataset.revealReady = ``;

  for (const watched of targets.keys()) {
    observer.observe(watched);
  }
}

/**
 * Tracks the pointer over the feature grid so that the cards can be lit from
 * where it stands. Every card gets the position in its own coordinates,
 * which makes the light spill across neighbors rather than stop at borders.
 */
export function initSpotlight() {
  const grid = document.querySelector<HTMLElement>(`.feature-grid`);
  if (!grid || !hasFinePointer())
    return;

  const cards = Array.from(grid.querySelectorAll<HTMLElement>(`.feature-card`));

  let x = 0;
  let y = 0;

  const update = perFrame(() => {
    const rects = cards.map(card => card.getBoundingClientRect());

    cards.forEach((card, index) => {
      const rect = rects[index]!;

      card.style.setProperty(`--pointer-x`, `${x - rect.left}px`);
      card.style.setProperty(`--pointer-y`, `${y - rect.top}px`);
    });
  });

  grid.addEventListener(`pointermove`, event => {
    x = event.clientX;
    y = event.clientY;

    grid.classList.add(`is-lit`);
    update();
  }, {passive: true});

  grid.addEventListener(`pointerleave`, () => {
    grid.classList.remove(`is-lit`);
  });
}

/**
 * Shifts the hero illustration against the pointer. The movement itself is
 * a CSS transform; this only publishes where the pointer is.
 */
export function initParallax() {
  const visual = document.querySelector<HTMLElement>(`.hero-visual`);
  if (!visual || !hasFinePointer() || prefersReducedMotion())
    return;

  let x = 0;
  let y = 0;

  const update = perFrame(() => {
    // No point in restyling the hero once it has scrolled away
    if (window.scrollY > window.innerHeight)
      return;

    visual.style.setProperty(`--parallax-x`, x.toFixed(3));
    visual.style.setProperty(`--parallax-y`, y.toFixed(3));
  });

  window.addEventListener(`pointermove`, event => {
    x = event.clientX / window.innerWidth * 2 - 1;
    y = event.clientY / window.innerHeight * 2 - 1;

    update();
  }, {passive: true});
}

/**
 * Counts from zero up to `value`, in step with whatever else is animating
 * over the same duration.
 */
export function countUp(element: HTMLElement, value: number, durationMs: number, format: (value: number) => string) {
  if (prefersReducedMotion() || durationMs <= 0) {
    element.textContent = format(value);
    return;
  }

  let start = 0;

  const step = (timestamp: number) => {
    start ||= timestamp;

    const progress = Math.min(1, (timestamp - start) / durationMs);
    const eased = 1 - Math.pow(1 - progress, 3);

    element.textContent = format(value * eased);

    if (progress < 1) {
      requestAnimationFrame(step);
    }
  };

  element.textContent = format(0);
  requestAnimationFrame(step);
}

export interface Ticker {
  restart: () => void;
  pause: () => void;
  resume: () => void;
}

/**
 * A timer that shows how long is left: the progress bar is the clock, which
 * guarantees that what is displayed and what happens never drift apart.
 */
export function createTicker(bar: HTMLElement | null, durationMs: number, onElapsed: () => void): Ticker {
  // Without a bar to animate (or the wish to see one move), a plain timer
  // does the job
  if (!bar || typeof bar.animate !== `function` || prefersReducedMotion()) {
    let timer = window.setInterval(onElapsed, durationMs);

    const restart = () => {
      window.clearInterval(timer);
      timer = window.setInterval(onElapsed, durationMs);
    };

    return {restart, pause: () => window.clearInterval(timer), resume: restart};
  }

  const animation = bar.animate([{transform: `scaleX(0)`}, {transform: `scaleX(1)`}], {
    duration: durationMs,
    easing: `linear`,
    fill: `forwards`,
  });

  animation.addEventListener(`finish`, onElapsed);

  return {
    restart: () => {
      animation.cancel();
      animation.play();
    },
    pause: () => animation.pause(),
    resume: () => {
      if (animation.playState === `paused`) {
        animation.play();
      }
    },
  };
}

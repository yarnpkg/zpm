import {createStarfield}                                                                         from '../starfield';
import type {StarfieldState}                                                                     from '../starfield';

import {detectTier, getForcedTier, getQuality, nextTierDown, prefersReducedMotion, rememberTier} from './quality';
import type {SkyScene}                                                                           from './scene';

export interface MountSkyOptions {
  // The 2D canvas provided by the layout; used when WebGL isn't an option
  fallbackCanvas: HTMLCanvasElement;
  fallbackState: StarfieldState;

  // Element the moon is drawn over
  moonAnchor: HTMLElement | null;

  // Picture whose outline is cut out of the sky
  catImage: HTMLImageElement | null;
}

function whenIdle(callback: () => void) {
  if (typeof window.requestIdleCallback === `function`) {
    window.requestIdleCallback(callback, {timeout: 800});
  } else {
    setTimeout(callback, 120);
  }
}

// Not every browser honors `failIfMajorPerformanceCaveat`, so the name of
// the renderer is checked as well
function isSoftwareRenderer(context: WebGL2RenderingContext) {
  const info = context.getExtension(`WEBGL_debug_renderer_info`);
  const renderer = info ? String(context.getParameter(info.UNMASKED_RENDERER_WEBGL)) : ``;

  return /swiftshader|llvmpipe|softpipe|software|basic render/i.test(renderer);
}

/**
 * Mounts the best sky the device can afford. The 3D runtime is only fetched
 * once we know it will be used, and never blocks the first paint: until it
 * arrives, the page shows the CSS gradient it has always had.
 */
export function mountSky({fallbackCanvas, fallbackState, moonAnchor, catImage}: MountSkyOptions) {
  const root = document.documentElement;

  let tier = detectTier();
  let scene: SkyScene | null = null;
  let canvas: HTMLCanvasElement | null = null;
  let reinitFallback: (() => void) | null = null;

  // Set once a scene had to give up: whatever replaces it shouldn't ask
  // for more pixels than the device just proved unable to fill
  let struggled = false;

  function mountFallback() {
    if (reinitFallback)
      return;

    root.dataset.sky = `2d`;

    fallbackCanvas.style.display = ``;

    // Honoring the motion preference: stars still twinkle, but the sky no
    // longer rotates
    if (prefersReducedMotion())
      fallbackState.starSpeed = 0;

    reinitFallback = createStarfield(fallbackCanvas, fallbackState).initStars;
  }

  function unmountScene() {
    scene?.dispose();
    scene = null;

    canvas?.remove();
    canvas = null;

    delete root.dataset.moon;
  }

  async function mountScene() {
    // A software renderer can draw the scene, just not at an acceptable
    // frame rate; the browser tells us about it if we ask upfront
    const strict = getForcedTier() === null;

    const element = document.createElement(`canvas`);
    element.className = `sky-gl`;
    element.setAttribute(`aria-hidden`, `true`);

    const context = element.getContext(`webgl2`, {
      alpha: true,
      antialias: false,
      depth: false,
      stencil: false,
      premultipliedAlpha: true,
      failIfMajorPerformanceCaveat: strict,
    });

    if (!context)
      throw new Error(`WebGL2 is not available`);

    if (strict && isSoftwareRenderer(context))
      throw new Error(`WebGL2 is not hardware accelerated`);

    const {createSkyScene} = await import(`./scene`);

    element.addEventListener(`webglcontextlost`, event => {
      event.preventDefault();

      // Contexts of canvases we already discarded are expected to go away
      if (canvas !== element)
        return;

      unmountScene();
      mountFallback();
    });

    const quality = getQuality(tier);
    if (struggled)
      quality.maxPixelRatio = 1;

    fallbackCanvas.style.display = `none`;
    fallbackCanvas.after(element);

    canvas = element;
    scene = createSkyScene({
      canvas: element,
      context,
      quality,
      theme: fallbackState.theme,
      moonAnchor,
      catImage,
      onMoonRise: () => {
        // Tells the page that the outline standing in for the moon, and
        // the picture standing in for the cat, can step aside
        root.dataset.moon = ``;
      },
      onStruggle: stepDown,
    });

    root.dataset.sky = tier;

    // Lets the first frame land before the canvas fades in
    requestAnimationFrame(() => {
      element.classList.add(`is-ready`);
    });
  }

  function stepDown() {
    // A tier forced from the URL is meant to be looked at, however slow
    const next = getForcedTier() === null ? nextTierDown(tier) : null;
    if (!next)
      return;

    tier = next;
    struggled = true;

    rememberTier(tier);

    unmountScene();
    mount();
  }

  function mount() {
    if (tier === `2d`) {
      mountFallback();
      return;
    }

    mountScene().catch(() => {
      unmountScene();
      mountFallback();
    });
  }

  window.addEventListener(`themechange`, event => {
    const theme = (event as CustomEvent<string>).detail;
    fallbackState.theme = theme;

    // When the theme is revealed through a view transition, the new state
    // has to be final by the time the browser captures it
    scene?.setTheme(theme, root.classList.contains(`theme-transition`));
    reinitFallback?.();
  });

  if (tier === `2d`) {
    mountFallback();
  } else {
    whenIdle(mount);
  }
}

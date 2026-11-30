/**
 * Decides how much of the animated sky a device gets.
 *
 *   high    Full WebGL scene at up to 2x pixel density
 *   low     Same scene with fewer stars, a coarser nebula, and no shadows
 *           on the little worlds
 *   static  WebGL scene rendered on demand only (no animation loop)
 *   2d      The original canvas starfield; no WebGL involved
 *
 * The initial guess is deliberately conservative, and the scene keeps
 * measuring its own frame times afterwards so that it can step down a tier
 * on devices that turn out to be slower than they claim.
 */
export type SkyTier = `high` | `low` | `static` | `2d`;

export interface SkyQuality {
  tier: SkyTier;

  // Upper bound for the canvas backing store density
  maxPixelRatio: number;

  starCount: number;

  // Width in pixels of the offscreen buffer the nebula is rendered into
  nebulaWidth: number;

  // How many steps rays may take to find the surface of the little worlds,
  // and whether what stands on them casts shadows
  worldSteps: number;
  worldShadows: boolean;

  // Whether the scene reacts to the pointer
  pointer: boolean;
}

const TIER_ORDER: Array<SkyTier> = [`high`, `low`, `static`, `2d`];
const STORAGE_KEY = `yarn-sky-tier`;

interface NavigatorHints {
  deviceMemory?: number;
  connection?: {saveData?: boolean};
}

function readStoredTier(): SkyTier | null {
  try {
    const stored = sessionStorage.getItem(STORAGE_KEY) as SkyTier | null;
    return stored && TIER_ORDER.includes(stored) ? stored : null;
  } catch {
    return null;
  }
}

export function rememberTier(tier: SkyTier) {
  try {
    sessionStorage.setItem(STORAGE_KEY, tier);
  } catch {
    // Storage may be unavailable (private mode, sandboxed frames, ...)
  }
}

export function nextTierDown(tier: SkyTier): SkyTier | null {
  const index = TIER_ORDER.indexOf(tier);
  return TIER_ORDER[index + 1] ?? null;
}

function worstOf(a: SkyTier, b: SkyTier): SkyTier {
  return TIER_ORDER.indexOf(a) >= TIER_ORDER.indexOf(b) ? a : b;
}

export function prefersReducedMotion(): boolean {
  return window.matchMedia(`(prefers-reduced-motion: reduce)`).matches;
}

/**
 * Lets the tier be forced from the URL (`?sky=low`), which is handy both to
 * preview what low-end devices get and to bypass the software-renderer check
 * in headless browsers.
 */
export function getForcedTier(): SkyTier | null {
  const forced = new URLSearchParams(window.location.search).get(`sky`) as SkyTier | null;
  return forced && TIER_ORDER.includes(forced) ? forced : null;
}

export function detectTier(): SkyTier {
  const forced = getForcedTier();
  if (forced)
    return forced;

  const hints = navigator as Navigator & NavigatorHints;

  // People who asked for less data shouldn't pay for the 3D runtime
  if (hints.connection?.saveData)
    return `2d`;

  const memory = hints.deviceMemory ?? 8;
  const cores = navigator.hardwareConcurrency ?? 8;

  let tier: SkyTier = `high`;

  if (memory <= 2 || cores <= 2)
    tier = `static`;
  else if (memory <= 4 || cores <= 4)
    tier = `low`;

  // Phones have the pixel density of a desktop but a fraction of its fill rate
  const smallScreen = Math.min(window.screen.width, window.screen.height) < 600;
  if (smallScreen && window.matchMedia(`(pointer: coarse)`).matches)
    tier = worstOf(tier, `low`);

  // Animations are off the table; a single frame costs the same on any tier
  if (prefersReducedMotion())
    tier = worstOf(tier, `static`);

  // A previous page view may have found this device to be slower than it looks
  const stored = readStoredTier();
  if (stored)
    tier = worstOf(tier, stored);

  return tier;
}

export function getQuality(tier: SkyTier): SkyQuality {
  const finePointer = window.matchMedia(`(hover: hover) and (pointer: fine)`).matches;

  switch (tier) {
    case `high`: return {
      tier,
      maxPixelRatio: 2,
      starCount: 12000,
      nebulaWidth: 384,
      worldSteps: 64,
      worldShadows: true,
      pointer: finePointer,
    };

    case `low`: return {
      tier,
      maxPixelRatio: 1.5,
      starCount: 6500,
      nebulaWidth: 224,
      worldSteps: 44,
      worldShadows: false,
      pointer: finePointer,
    };

    default: return {
      tier,
      maxPixelRatio: 1.5,
      starCount: 6500,
      nebulaWidth: 224,
      worldSteps: 44,
      worldShadows: false,
      pointer: false,
    };
  }
}

/**
 * GLSL sources for the homepage sky. Everything is written against the
 * `ShaderMaterial` prelude from Three.js, which provides `position`,
 * `modelViewMatrix`, `projectionMatrix`, and maps the WebGL1 keywords used
 * below (`attribute`, `varying`, `gl_FragColor`) onto their WebGL2 equivalents.
 *
 * All fragments output premultiplied alpha. Since the canvas is transparent
 * and sits on top of the CSS sky gradient, an alpha lower than the color
 * makes a fragment partly additive: that's how glows brighten the page
 * underneath without the scene having to know what is painted there.
 */

const NOISE = /* glsl */`
  float hash(vec3 p) {
    p = fract(p * 0.3183099 + 0.1);
    p *= 17.0;
    return fract(p.x * p.y * p.z * (p.x + p.y + p.z));
  }

  float noise(vec3 x) {
    vec3 i = floor(x);
    vec3 f = fract(x);
    f = f * f * (3.0 - 2.0 * f);

    return mix(
      mix(mix(hash(i + vec3(0.0, 0.0, 0.0)), hash(i + vec3(1.0, 0.0, 0.0)), f.x),
          mix(hash(i + vec3(0.0, 1.0, 0.0)), hash(i + vec3(1.0, 1.0, 0.0)), f.x), f.y),
      mix(mix(hash(i + vec3(0.0, 0.0, 1.0)), hash(i + vec3(1.0, 0.0, 1.0)), f.x),
          mix(hash(i + vec3(0.0, 1.0, 1.0)), hash(i + vec3(1.0, 1.0, 1.0)), f.x), f.y),
      f.z
    );
  }

  float fbm(vec3 p) {
    float amplitude = 0.5;
    float sum = 0.0;

    for (int i = 0; i < OCTAVES; i++) {
      sum += amplitude * noise(p);
      p = p * 2.02 + vec3(1.7, 9.2, 3.1);
      amplitude *= 0.5;
    }

    return sum;
  }
`;

/* ─────────────────────────────── Stars ─────────────────────────────── */

export const STARS_VERTEX = /* glsl */`
  // x: core radius in CSS pixels, y: random phase, z: twinkle speed, w: temperature
  attribute vec4 aStar;
  attribute float aBright;

  uniform float uTime;
  uniform float uPixelRatio;
  uniform float uIntro;
  uniform float uTheme;
  uniform float uOpacity;
  uniform float uPointerOn;
  uniform vec2 uPointer;
  uniform vec2 uViewport;

  varying vec3 vColor;
  varying float vAlpha;
  varying float vCore;
  varying float vSoft;
  varying float vBig;

  void main() {
    vec4 viewPosition = modelViewMatrix * vec4(position, 1.0);
    gl_Position = projectionMatrix * viewPosition;

    // Stars swell a little when the pointer sweeps over them
    vec2 ndc = gl_Position.xy / gl_Position.w;
    vec2 delta = (ndc - uPointer) * 0.5 * uViewport;
    float near = uPointerOn * exp(-dot(delta, delta) / (150.0 * 150.0));

    float phase = aStar.y * 6.2831853;
    float twinkle = 0.62 + 0.38 * sin(uTime * aStar.z + phase);
    float glint = pow(max(0.0, sin(uTime * aStar.z * 2.3 + phase * 7.0)), 18.0);

    // Each star ignites at its own moment of the intro
    float appear = smoothstep(aStar.y * 0.75, aStar.y * 0.75 + 0.25, uIntro);

    float big = smoothstep(1.05, 1.9, aStar.x);
    float radius = aStar.x * (1.0 + near * 0.7 + glint * 0.2) * mix(0.4, 1.0, appear);

    // Bright stars get a sprite large enough to hold their halo and spikes
    float sprite = radius * 2.0 * mix(1.7, 5.0, big) * uPixelRatio;
    float size = max(sprite, 2.0);

    // Stars smaller than a couple of device pixels would shimmer as they
    // drift across the pixel grid; they're drawn larger and dimmer instead
    float coverage = min(1.0, (sprite * sprite) / (size * size));

    gl_PointSize = size;

    vCore = (radius * 2.0 * uPixelRatio) / size;
    vSoft = 1.5 / size;
    vBig = big;

    vec3 warm = vec3(1.0, 0.86, 0.70);
    vec3 cool = vec3(0.76, 0.85, 1.0);
    vec3 night = mix(vec3(1.0), warm, smoothstep(0.22, 0.0, aStar.w));
    night = mix(night, cool, smoothstep(0.62, 1.0, aStar.w));

    vColor = mix(night, vec3(1.0, 0.78, 0.39), uTheme);
    vAlpha = aBright * twinkle * appear * coverage * uOpacity * (1.0 + near * 1.4 + glint * 0.6);
  }
`;

export const STARS_FRAGMENT = /* glsl */`
  varying vec3 vColor;
  varying float vAlpha;
  varying float vCore;
  varying float vSoft;
  varying float vBig;

  void main() {
    vec2 p = gl_PointCoord * 2.0 - 1.0;
    float r = length(p);

    float core = 1.0 - smoothstep(vCore - vSoft, vCore + vSoft, r);
    float fade = 1.0 - smoothstep(0.6, 1.0, r);

    float halo = vBig * 0.20 * exp(-r * r * 5.0) * fade;
    float spikes = vBig * 0.34 * fade * (
      exp(-abs(p.y) * 26.0 - abs(p.x) * 3.4) +
      exp(-abs(p.x) * 26.0 - abs(p.y) * 3.4)
    );

    float alpha = clamp(core + halo + spikes, 0.0, 1.0) * min(vAlpha, 1.0);
    if (alpha < 0.003)
      discard;

    gl_FragColor = vec4(vColor * alpha, alpha);
  }
`;

/* ─────────────────────────── Constellations ─────────────────────────── */

export const LINES_VERTEX = /* glsl */`
  // x: 0 at the start of the edge and 1 at its end, y: edge index, z: edge count
  attribute vec3 aEdge;

  // x: how much of the constellation has been drawn, y: how lit it is
  attribute vec2 aAnim;

  varying vec3 vEdge;
  varying vec2 vAnim;

  void main() {
    vEdge = aEdge;
    vAnim = aAnim;

    gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
  }
`;

export const LINES_FRAGMENT = /* glsl */`
  uniform float uIntro;
  uniform float uTheme;
  uniform float uOpacity;

  varying vec3 vEdge;
  varying vec2 vAnim;

  void main() {
    // Edges are drawn one after the other, like a pen tracing the figure
    float local = clamp(vAnim.x * vEdge.z - vEdge.y, 0.0, 1.0);
    float drawn = 1.0 - smoothstep(local - 0.03, local, vEdge.x);

    float drawing = step(0.001, local) * (1.0 - step(0.999, local));
    float tip = drawing * exp(-pow((vEdge.x - local) * 9.0, 2.0));

    float rest = mix(0.085, 0.06, uTheme) * smoothstep(0.55, 1.0, uIntro);
    float lit = vAnim.y * (drawn * mix(0.30, 0.18, uTheme) + tip * mix(0.45, 0.22, uTheme));

    float alpha = (rest * mix(1.0, drawn, vAnim.y) + lit) * uOpacity;
    vec3 color = mix(vec3(0.78, 0.82, 1.0), vec3(0.05, 0.06, 0.19), uTheme);

    gl_FragColor = vec4(color * alpha, alpha);
  }
`;

/* ─────────────────────────────── Nebula ─────────────────────────────── */

export const FULLSCREEN_VERTEX = /* glsl */`
  varying vec2 vUv;

  void main() {
    vUv = position.xy * 0.5 + 0.5;
    gl_Position = vec4(position.xy, 0.0, 1.0);
  }
`;

/**
 * Rendered into a small offscreen buffer: the clouds have no detail finer
 * than a few dozen pixels, so shading them at full resolution would spend
 * most of the frame budget on something nobody can see.
 *
 * The noise is sampled along the view direction once it has been brought
 * back into the frame of the rotating sky, which keeps the clouds glued to
 * the stars rather than to the screen.
 */
export const NEBULA_FRAGMENT = /* glsl */`
  #define OCTAVES 4

  uniform mat3 uCamera;
  uniform mat3 uSkyInverse;
  uniform vec2 uTan;
  uniform vec3 uBand;
  uniform float uTime;
  uniform float uTheme;
  uniform float uIntro;

  varying vec2 vUv;

  ${NOISE}

  void main() {
    vec2 ndc = vUv * 2.0 - 1.0;
    vec3 direction = uSkyInverse * (uCamera * normalize(vec3(ndc * uTan, -1.0)));

    // The galactic plane: a great circle the dust gathers around
    float latitude = dot(direction, uBand);
    float band = exp(-latitude * latitude / 0.09);

    vec3 q = direction * 2.3;
    vec3 warp = vec3(
      fbm(q + vec3(0.0, 0.0, uTime * 0.018)),
      fbm(q + vec3(5.2, 1.3, -uTime * 0.014)),
      fbm(q + vec3(2.1, 7.7, 3.3))
    );

    float clouds = fbm(q * 1.35 + warp * 1.7);
    float lanes = fbm(q * 3.4 + warp * 0.9);

    float wisps = smoothstep(0.40, 0.82, clouds);
    float density = wisps * (0.30 + 1.05 * band) * (1.0 - 0.55 * smoothstep(0.45, 0.75, lanes) * band);
    density *= uIntro;

    vec3 violet = vec3(0.40, 0.24, 0.92);
    vec3 azure = vec3(0.10, 0.44, 0.86);
    vec3 rose = vec3(0.86, 0.28, 0.62);

    vec3 hue = mix(violet, azure, smoothstep(0.30, 0.70, warp.x));
    hue = mix(hue, rose, smoothstep(0.52, 0.80, warp.y) * 0.55);

    // At night the clouds emit light; during the day they're pale haze
    vec4 night = vec4(hue * density * 0.36, density * 0.04);
    vec4 day = vec4(vec3(1.0) * density * 0.30, density * 0.30);

    vec4 color = mix(night, day, uTheme);

    // The buffer only has eight bits per channel, most of which would be
    // wasted on values this dark; a square root spreads them out
    gl_FragColor = vec4(sqrt(color.rgb), color.a);
  }
`;

export const NEBULA_COMPOSITE_FRAGMENT = /* glsl */`
  uniform sampler2D uNebula;
  uniform vec2 uResolution;

  varying vec2 vUv;

  void main() {
    vec4 encoded = texture2D(uNebula, vUv);
    vec3 color = encoded.rgb * encoded.rgb;

    // A touch of noise hides the banding that slow gradients would show
    vec2 pixel = vUv * uResolution;
    float dither = fract(sin(dot(pixel, vec2(12.9898, 78.233))) * 43758.5453) - 0.5;
    color = max(vec3(0.0), color + dither * (1.5 / 255.0) * step(0.002, encoded.a + color.r + color.g + color.b));

    gl_FragColor = vec4(color, encoded.a);
  }
`;

/* ──────────────────────────── Shooting stars ──────────────────────────── */

export const METEOR_VERTEX = /* glsl */`
  uniform vec2 uHead;
  uniform vec2 uDirection;
  uniform vec2 uViewport;
  uniform float uLength;
  uniform float uWidth;

  varying vec2 vTrail;

  void main() {
    // x runs from the tail (0) to the head (1), y across the streak
    vTrail = position.xy;

    vec2 normal = vec2(-uDirection.y, uDirection.x);
    vec2 pixel = uHead - uDirection * uLength * (1.0 - position.x) + normal * position.y * uWidth;

    gl_Position = vec4(pixel.x / uViewport.x * 2.0 - 1.0, 1.0 - pixel.y / uViewport.y * 2.0, 0.0, 1.0);
  }
`;

export const METEOR_FRAGMENT = /* glsl */`
  uniform float uAlpha;
  uniform float uLength;
  uniform float uWidth;

  varying vec2 vTrail;

  void main() {
    float across = 1.0 - smoothstep(0.0, 1.0, abs(vTrail.y));
    float trail = pow(vTrail.x, 2.4) * across * across;

    float fromHead = (1.0 - vTrail.x) * uLength / uWidth;
    float head = exp(-fromHead * fromHead * 0.35) * across;

    float alpha = clamp(trail * 0.55 + head, 0.0, 1.0) * uAlpha;

    gl_FragColor = vec4(vec3(1.0, 0.96, 0.86) * alpha, alpha * 0.6);
  }
`;

/* ───────────────────────────── Yarn moon ───────────────────────────── */

/**
 * The moon is projected by hand rather than through a camera: it has to sit
 * exactly on top of a DOM element, so its position and radius are expressed
 * in CSS pixels and only its orientation lives in 3D.
 */
const MOON_PROJECTION = /* glsl */`
  uniform vec2 uCenter;
  uniform vec2 uViewport;
  uniform float uRadius;

  vec4 projectMoon(vec3 p) {
    vec2 pixel = uCenter + vec2(p.x, -p.y) * uRadius;
    return vec4(pixel.x / uViewport.x * 2.0 - 1.0, 1.0 - pixel.y / uViewport.y * 2.0, 0.0, 1.0);
  }
`;

const MOON_PALETTE = /* glsl */`
  uniform float uTheme;
  uniform vec3 uLight;

  // How much of the light reaches a point of the sphere. The ramp is wide
  // and never reaches zero: the night side stays readable, as if lit by
  // the glow of the sky around it
  float moonLight(vec3 normal) {
    return mix(0.20, 1.0, smoothstep(-0.65, 0.85, dot(normal, uLight)));
  }
`;

export const MOON_BODY_VERTEX = /* glsl */`
  uniform float uExtent;

  varying vec2 vDisc;

  ${MOON_PROJECTION}

  void main() {
    vDisc = position.xy * uExtent;
    gl_Position = projectMoon(vec3(vDisc, 0.0));
  }
`;

/**
 * Draws what sits underneath the threads: the shaded core of the ball, the
 * thin atmosphere hugging its limb, and the glow it casts onto the sky.
 */
export const MOON_BODY_FRAGMENT = /* glsl */`
  uniform float uRadius;
  uniform float uOpacity;

  varying vec2 vDisc;

  ${MOON_PALETTE}

  void main() {
    float r = length(vDisc);
    float soft = 1.5 / uRadius;

    float inside = 1.0 - smoothstep(1.0 - soft, 1.0 + soft, r);
    vec3 normal = vec3(vDisc, sqrt(max(0.0, 1.0 - r * r)));
    float light = moonLight(normal);

    vec3 coreNight = mix(vec3(0.030, 0.034, 0.105), vec3(0.115, 0.120, 0.330), light);
    vec3 coreDay = mix(vec3(0.80, 0.62, 0.46), vec3(0.99, 0.90, 0.74), light);
    vec3 core = mix(coreNight, coreDay, uTheme);

    vec3 glowNight = vec3(0.56, 0.52, 1.0);
    vec3 glowDay = vec3(1.0, 0.80, 0.50);
    vec3 glow = mix(glowNight, glowDay, uTheme);

    // The rim catches the light the way a thin atmosphere would
    float rim = pow(r, 7.0) * inside * (0.25 + 0.75 * light);

    // Outside the disc, light spills onto the sky and falls off quickly
    float away = max(0.0, r - 1.0);
    float spill = (1.0 - inside) * (0.34 * exp(-away * 5.5) + 0.10 * exp(-away * 1.7));
    spill *= 1.0 - smoothstep(0.75, 1.0, r / 2.6);

    vec4 body = vec4(core, 1.0) * inside * mix(0.90, 0.96, uTheme);
    body.rgb += glow * rim * mix(0.50, 0.30, uTheme);

    // Emitted at night, painted during the day (where adding light to an
    // already bright sky would be invisible)
    vec4 halo = vec4(glow * spill, spill * mix(0.10, 0.75, uTheme));

    gl_FragColor = (body + halo) * uOpacity;
  }
`;

export const MOON_THREAD_VERTEX = /* glsl */`
  // x: distance along the thread, y: -1 to 1 across it, z: seed, w: 1 for deep layers
  attribute vec4 aThread;

  uniform mat3 uRotation;

  varying vec3 vNormal;
  varying vec4 vThread;

  ${MOON_PROJECTION}

  void main() {
    vec3 rotated = uRotation * position;

    vNormal = normalize(rotated);
    vThread = aThread;

    gl_Position = projectMoon(rotated);
  }
`;

/**
 * Each thread is a flat ribbon lying on the sphere; the shading is what
 * turns it into yarn: a round profile across its width, and diagonal ridges
 * running along it like the plies of a twisted strand.
 */
export const MOON_THREAD_FRAGMENT = /* glsl */`
  #define PLY_FREQUENCY 78.0

  uniform float uOpacity;
  uniform float uDetail;

  varying vec3 vNormal;
  varying vec4 vThread;

  ${MOON_PALETTE}

  void main() {
    // The core of the ball is opaque: what's on the far side stays hidden
    if (vNormal.z < 0.0)
      discard;

    float across = vThread.y;

    // Screen-space derivatives tell how many pixels the thread covers, so
    // its edges stay one pixel soft whatever its size, and its ridges melt
    // into their average once they get too thin to be resolved
    float pixel = fwidth(across);
    float edge = 1.0 - smoothstep(1.0 - max(pixel * 1.5, 0.25), 1.0, abs(across));
    float profile = sqrt(max(0.0, 1.0 - across * across * 0.85));

    float phase = vThread.x * PLY_FREQUENCY;
    float resolved = 1.0 - smoothstep(0.6, 1.6, fwidth(phase));
    float ply = 0.5 + 0.5 * sin(phase + across * 2.4 + vThread.z * 40.0);
    float fiber = mix(0.84, mix(0.66, 1.0, ply), uDetail * resolved);

    float light = moonLight(vNormal);
    float deep = vThread.w;

    vec3 litNight = mix(vec3(0.80, 0.83, 1.0), vec3(0.58, 0.50, 0.96), vThread.z);
    vec3 shadeNight = mix(vec3(0.08, 0.09, 0.30), vec3(0.13, 0.09, 0.36), vThread.z);

    vec3 litDay = mix(vec3(1.0, 0.97, 0.90), vec3(1.0, 0.87, 0.68), vThread.z);
    vec3 shadeDay = mix(vec3(0.86, 0.66, 0.50), vec3(0.80, 0.56, 0.48), vThread.z);

    vec3 lit = mix(litNight, litDay, uTheme);
    vec3 shade = mix(shadeNight, shadeDay, uTheme);

    vec3 color = mix(shade, lit, light) * profile * fiber;
    color *= mix(1.0, mix(0.36, 0.74, uTheme), deep);

    // Ribbons seen edge-on near the limb fade into the body underneath
    float grazing = smoothstep(0.0, 0.16, vNormal.z);
    float alpha = edge * grazing * uOpacity;

    gl_FragColor = vec4(color * alpha, alpha);
  }
`;

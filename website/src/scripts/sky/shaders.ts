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

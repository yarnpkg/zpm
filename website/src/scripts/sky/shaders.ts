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

/* ─────────────────────────────── Moon ─────────────────────────────── */

/**
 * The moon is projected by hand rather than through a camera: it has to sit
 * exactly on top of a DOM element, so its position and radius are expressed
 * in CSS pixels and only its orientation lives in 3D.
 */
export const MOON_VERTEX = /* glsl */`
  uniform vec2 uCenter;
  uniform vec2 uViewport;
  uniform float uRadius;
  uniform float uExtent;

  varying vec2 vDisc;

  void main() {
    // Unit disc coordinates: the limb of the moon is at a distance of 1
    vDisc = position.xy * uExtent;

    vec2 pixel = uCenter + vec2(vDisc.x, -vDisc.y) * uRadius;
    gl_Position = vec4(pixel.x / uViewport.x * 2.0 - 1.0, 1.0 - pixel.y / uViewport.y * 2.0, 0.0, 1.0);
  }
`;

/**
 * Clears whatever was drawn where the moon stands: stars don't shine through
 * it, not even through the part of it that's in the shade.
 */
export const MOON_ERASE_FRAGMENT = /* glsl */`
  uniform float uRadius;
  uniform float uOpacity;

  varying vec2 vDisc;

  void main() {
    float soft = 1.5 / uRadius;
    float inside = 1.0 - smoothstep(1.0 - soft, 1.0 + soft, length(vDisc));

    gl_FragColor = vec4(0.0, 0.0, 0.0, inside * uOpacity);
  }
`;

/**
 * Shades the near side of the Moon from two maps derived from NASA's Lunar
 * Reconnaissance Orbiter data (see public/moon): how bright the ground is,
 * and which way it slopes. The slopes are what give craters and mountain
 * ranges their relief, most visible where the light grazes the surface.
 *
 * Both maps are equirectangular but only span the longitudes that can ever
 * face us, since the Moon keeps the same side turned toward its observer.
 */
export const MOON_FRAGMENT = /* glsl */`
  #define PI 3.14159265
  #define LONGITUDE_RANGE 3.66519143
  #define SLOPE_SCALE 1.3

  uniform sampler2D uAlbedo;
  uniform sampler2D uRelief;
  uniform mat3 uRotation;
  uniform vec3 uLight;
  uniform float uRadius;
  uniform float uTheme;
  uniform float uOpacity;
  uniform float uBump;

  varying vec2 vDisc;

  void main() {
    float r = length(vDisc);
    float soft = 1.5 / uRadius;
    float inside = 1.0 - smoothstep(1.0 - soft, 1.0 + soft, r);

    // Light the moon sheds on the sky around it, stronger on its lit side
    float away = max(0.0, r - 1.0);
    float facing = 0.62 + 0.38 * dot(vDisc / max(r, 0.001), normalize(uLight.xy));
    float spill = (1.0 - inside) * facing * (0.20 * exp(-away * 6.0) + 0.09 * exp(-away * 2.2));
    spill *= 1.0 - smoothstep(0.7, 1.0, r / 2.0);

    vec4 halo = mix(vec4(vec3(0.62, 0.70, 1.0) * spill, spill * 0.10), vec4(spill * 0.22), uTheme);

    if (inside <= 0.0) {
      gl_FragColor = halo * uOpacity;
      return;
    }

    // Normal of the sphere under this pixel, then the spot of the Moon it
    // corresponds to once its rotation is undone
    vec2 disc = vDisc / max(r, 1.0);
    vec3 normal = vec3(disc, sqrt(max(0.0, 1.0 - dot(disc, disc))));
    vec3 local = normal * uRotation;

    float longitude = atan(local.x, local.z);
    float latitude = asin(clamp(local.y, -1.0, 1.0));
    vec2 uv = vec2(longitude / LONGITUDE_RANGE + 0.5, latitude / PI + 0.5);

    float albedo = texture2D(uAlbedo, uv).r;

    // The two slopes are stored side by side in the same image
    float column = clamp(uv.x, 0.002, 0.998) * 0.5;
    float slopeEast = (texture2D(uRelief, vec2(column, uv.y)).r - 0.5) / SLOPE_SCALE;
    float slopeNorth = (texture2D(uRelief, vec2(column + 0.5, uv.y)).r - 0.5) / SLOPE_SCALE;

    // Toward the limb the ground is seen at such a grazing angle that its
    // relief would shrink to less than a pixel, and turn into noise
    float bump = uBump * smoothstep(0.0, 0.45, normal.z);

    vec3 east = normalize(vec3(local.z, 0.0, -local.x));
    vec3 north = cross(local, east);
    vec3 terrain = uRotation * normalize(local - bump * (slopeEast * east + slopeNorth * north));

    // Lunar dust reflects light back where it came from much more than a
    // matte ball would, which is why the full moon looks like a flat disc
    // rather than a shaded sphere; a Lommel-Seeliger term accounts for it
    float incidence = max(dot(terrain, uLight), 0.0);
    float matte = incidence;
    float dusty = incidence / (incidence + max(normal.z, 0.0) + 0.08);
    float terminator = smoothstep(-0.05, 0.12, dot(normal, uLight));
    float light = mix(matte, dusty * 1.9, 0.5) * terminator;

    float tone = pow(albedo, 1.45) * 1.6;
    float lit = clamp(tone * light, 0.0, 1.0);

    // At night: a cool white surface, with the shaded part barely lifted
    // by the light the Earth sends back
    vec3 earthshine = vec3(0.030, 0.038, 0.085) * (0.5 + albedo);
    vec4 night = vec4(vec3(0.90, 0.93, 1.0) * lit + earthshine * (1.0 - terminator * 0.7), 1.0);

    // By day only what the Sun lights stands out from the sky: the rest of
    // the disc is as blue as the air in front of it
    float daylight = lit * 0.82;
    vec4 day = vec4(vec3(1.0, 0.99, 0.97) * daylight, daylight);

    gl_FragColor = (mix(night, day, uTheme) * inside + halo) * uOpacity;
  }
`;

/* ─────────────────────────────── Cat ─────────────────────────────── */

export const CAT_VERTEX = /* glsl */`
  // x, y, width, height of the picture, in CSS pixels
  uniform vec4 uRect;
  uniform vec2 uViewport;

  varying vec2 vUv;

  void main() {
    vUv = vec2(position.x, 1.0 - position.y);

    vec2 pixel = uRect.xy + position.xy * uRect.zw;
    gl_Position = vec4(pixel.x / uViewport.x * 2.0 - 1.0, 1.0 - pixel.y / uViewport.y * 2.0, 0.0, 1.0);
  }
`;

/**
 * The cat isn't drawn: it's what is left when its outline is removed from
 * everything else, moon included. Only its alpha channel is used, to erase
 * what the canvas holds underneath.
 */
export const CAT_FRAGMENT = /* glsl */`
  uniform sampler2D uCat;
  uniform float uOpacity;

  varying vec2 vUv;

  void main() {
    gl_FragColor = vec4(0.0, 0.0, 0.0, texture2D(uCat, vUv).a * uOpacity);
  }
`;

/**
 * GLSL sources for the little worlds floating around the cat.
 *
 * Each world is a single quad whose fragment shader sphere-traces a signed
 * distance field: the planet, what grows or stands on it, and the kitten
 * who lives there. Describing shapes by their distance rather than by
 * triangles is what lets them melt into each other like modelling clay, and
 * it gives soft shadows and antialiased outlines almost for free.
 *
 * Rays are parallel (the worlds are small and far away), which also keeps
 * them exactly where the page layout says they should be.
 */

export const WORLD_VERTEX = /* glsl */`
  uniform vec2 uCenter;
  uniform vec2 uViewport;
  uniform float uRadius;
  uniform float uExtent;

  varying vec2 vPoint;

  void main() {
    // In units of the planet's radius, with the vertical axis pointing up
    vPoint = position.xy * uExtent;

    vec2 pixel = uCenter + vec2(vPoint.x, -vPoint.y) * uRadius;
    gl_Position = vec4(pixel.x / uViewport.x * 2.0 - 1.0, 1.0 - pixel.y / uViewport.y * 2.0, 0.0, 1.0);
  }
`;

export const WORLD_FRAGMENT = /* glsl */`
  #define GROUND 1.0
  #define CAT 2.0
  #define LEAVES 3.0
  #define WOOD 4.0
  #define WALL 5.0
  #define ROOF 6.0
  #define BULB 7.0
  #define RING 8.0
  #define BOX 9.0
  #define PETAL 10.0
  #define METAL 11.0
  #define PAINT 12.0

  // What lives on the planet: 0 trees, 1 a ring, 2 a hut and its lamp,
  // 3 a mailbox among flowers; 9 is a parcel on its own, in flight
  uniform int uKind;

  uniform mat3 uRotation;
  uniform vec3 uLight;
  uniform vec3 uBase;
  uniform vec3 uAccent;
  uniform float uSeed;

  uniform vec3 uCatUp;
  uniform vec3 uCatForward;
  uniform float uCatSize;
  uniform float uCatHop;
  uniform float uCatLean;
  uniform float uParcel;

  uniform float uTime;
  uniform float uTheme;
  uniform float uOpacity;
  uniform float uPixel;

  varying vec2 vPoint;

  /* Distances */

  float smin(float a, float b, float k) {
    float h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
  }

  float smax(float a, float b, float k) {
    return -smin(-a, -b, k);
  }

  float sdSphere(vec3 p, float r) {
    return length(p) - r;
  }

  // A capsule whose radius goes from r1 at a to r2 at b
  float sdStick(vec3 p, vec3 a, vec3 b, float r1, float r2) {
    vec3 pa = p - a;
    vec3 ba = b - a;
    float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);

    return length(pa - ba * h) - mix(r1, r2, h);
  }

  float sdBox(vec3 p, vec3 size, float radius) {
    vec3 q = abs(p) - size + radius;
    return length(max(q, 0.0)) + min(max(q.x, max(q.y, q.z)), 0.0) - radius;
  }

  vec2 closer(vec2 a, vec2 b) {
    return a.x < b.x ? a : b;
  }

  vec3 turn(vec3 p, float angle) {
    float c = cos(angle);
    float s = sin(angle);

    return vec3(c * p.x + s * p.z, p.y, c * p.z - s * p.x);
  }

  /* The kitten: sitting, about a unit and a half tall, facing +z */

  vec3 catSpace(vec3 q) {
    vec3 right = cross(uCatUp, uCatForward);
    vec3 o = q - uCatUp * (0.975 + uCatHop);

    return vec3(dot(o, right), dot(o, uCatUp), dot(o, uCatForward)) / uCatSize;
  }

  float sdCat(vec3 c) {
    // Hopping stretches it a little, the way a spring would
    c.y /= 1.0 + uCatHop * 0.9;

    // The head leans toward whoever it's talking to
    vec3 h = c - vec3(0.0, 1.03, 0.10);
    h.xy = vec2(h.x * cos(uCatLean) - h.y * sin(uCatLean), h.x * sin(uCatLean) + h.y * cos(uCatLean));

    float body = smin(sdSphere(c - vec3(0.0, 0.36, 0.0), 0.37), sdSphere(c - vec3(0.0, 0.68, 0.05), 0.26), 0.14);
    float head = sdSphere(h, 0.31);

    vec3 ear = vec3(abs(h.x), h.yz);
    head = smin(head, sdStick(ear, vec3(0.16, 0.18, -0.02), vec3(0.27, 0.47, -0.05), 0.105, 0.012), 0.035);

    float paws = sdSphere(vec3(abs(c.x), c.yz) - vec3(0.14, 0.06, 0.30), 0.10);

    float sway = sin(uTime * 1.9 + uSeed * 9.0) * 0.13;
    vec3 tailMid = vec3(0.50, 0.14, -0.30);
    vec3 tailTip = vec3(0.66 + sway, 0.60, -0.18);
    float tail = smin(sdStick(c, vec3(0.16, 0.12, -0.24), tailMid, 0.085, 0.075), sdStick(c, tailMid, tailTip, 0.075, 0.055), 0.05);

    return smin(smin(smin(body, head, 0.045), paws, 0.06), tail, 0.06);
  }

  /* What stands on the planets */

  vec2 tree(vec3 q, vec3 dir, float size) {
    vec2 trunk = vec2(sdStick(q, dir * 0.95, dir * (1.0 + 0.36 * size), 0.055 * size, 0.035 * size), WOOD);

    vec3 crown = q - dir * (1.0 + 0.56 * size);
    float leaves = sdSphere(crown, 0.25 * size);
    leaves = smin(leaves, sdSphere(crown - vec3(0.15, 0.10, 0.05) * size, 0.17 * size), 0.06 * size);
    leaves = smin(leaves, sdSphere(crown - vec3(-0.14, 0.06, 0.08) * size, 0.16 * size), 0.06 * size);

    return closer(trunk, vec2(leaves, LEAVES));
  }

  vec2 flower(vec3 q, vec3 dir, float size) {
    vec2 stem = vec2(sdStick(q, dir * 0.97, dir * (1.0 + 0.17 * size), 0.018, 0.015), LEAVES);
    return closer(stem, vec2(sdSphere(q - dir * (1.0 + 0.20 * size), 0.062 * size), PETAL));
  }

  vec2 props(vec3 q) {
    vec2 hit = vec2(1e3, GROUND);

    if (uKind == 0) {
      hit = closer(hit, tree(q, normalize(vec3(-0.64, 0.68, 0.34)), 0.85));
      hit = closer(hit, tree(q, normalize(vec3(0.72, 0.52, 0.46)), 0.58));
    } else if (uKind == 1) {
      // A flat ring, tilted so that it shows its face
      vec3 r = vec3(q.x, q.y * 0.94 + q.z * 0.34, q.z * 0.94 - q.y * 0.34);
      r = vec3(r.x * 0.97 - r.y * 0.24, r.y * 0.97 + r.x * 0.24, r.z);
      float ring = max(abs(length(r.xz) - 1.52) - 0.17, abs(r.y) - 0.014);

      hit = closer(hit, vec2(ring, RING));
    } else if (uKind == 2) {
      // A round hut with a pointed roof and a lit window...
      vec3 home = normalize(vec3(-0.62, 0.66, 0.42));
      hit = closer(hit, vec2(sdStick(q, home * 0.96, home * 1.27, 0.185, 0.175), WALL));
      hit = closer(hit, vec2(sdStick(q, home * 1.29, home * 1.64, 0.265, 0.012), ROOF));
      hit = closer(hit, vec2(sdSphere(q - home * 1.15 - vec3(0.03, -0.02, 0.175), 0.058), BULB));

      // ...and a lamp post to find the way back
      vec3 post = normalize(vec3(0.80, 0.34, 0.50));
      hit = closer(hit, vec2(sdStick(q, post * 0.97, post * 1.50, 0.024, 0.020), METAL));
      hit = closer(hit, vec2(sdSphere(q - post * 1.55, 0.078), BULB));
    } else if (uKind == 3) {
      vec3 post = normalize(vec3(0.70, 0.52, 0.48));
      vec3 side = normalize(cross(post, vec3(0.0, 0.0, 1.0)));
      vec3 front = cross(side, post);
      vec3 b = q - post * 1.42;

      hit = closer(hit, vec2(sdStick(q, post * 0.97, post * 1.34, 0.030, 0.028), WOOD));
      hit = closer(hit, vec2(sdBox(vec3(dot(b, side), dot(b, post), dot(b, front)), vec3(0.15, 0.11, 0.20), 0.06), PAINT));

      hit = closer(hit, flower(q, normalize(vec3(-0.80, 0.42, 0.42)), 1.5));
      hit = closer(hit, flower(q, normalize(vec3(-0.62, 0.20, 0.76)), 1.2));
      hit = closer(hit, flower(q, normalize(vec3(-0.93, 0.10, 0.34)), 1.35));
    }

    return hit;
  }

  /* The whole world */

  // Everything that stands on the planet. Shapes are only evaluated when the
  // ray comes close to them: until then, the distance to a sphere that
  // contains them is all we need. The switch happens further out than
  // anything the shading samples, or it would show up as contour lines
  vec2 inhabitants(vec3 q) {
    vec2 hit = vec2(1e3, GROUND);

    vec3 c = catSpace(q);
    float catBound = (length(c - vec3(0.12, 0.78, 0.0)) - 1.12) * uCatSize;

    if (catBound < 0.22) {
      hit = closer(hit, vec2(sdCat(c) * uCatSize, CAT));

      if (uParcel > 0.01) {
        vec3 b = turn(c - vec3(-0.70, 0.02 + 0.21 * uParcel, 0.26), 0.5);
        hit = closer(hit, vec2(sdBox(b, vec3(0.25, 0.20, 0.25) * uParcel, 0.035 * uParcel) * uCatSize, BOX));
      }
    } else {
      hit = closer(hit, vec2(catBound, CAT));
    }

    float propBound = uKind == 1 ? max(abs(length(q) - 1.52) - 0.22, 0.0) : length(q) - 1.72;

    if (propBound < 0.22) {
      hit = closer(hit, props(q));
    } else {
      hit = closer(hit, vec2(propBound, GROUND));
    }

    return hit;
  }

  vec2 map(vec3 p) {
    // From the frame of the screen to the frame of the planet
    vec3 q = p * uRotation;

    if (uKind == 9)
      return vec2(sdBox(q, vec3(0.62, 0.50, 0.62), 0.07), BOX);

    // A ball of clay with a couple of thumbprints in it
    float ground = sdSphere(q, 1.0);
    ground = smax(ground, -sdSphere(q - normalize(vec3(0.38, -0.30, 0.87)) * 1.25, 0.33), 0.10);
    ground = smax(ground, -sdSphere(q - normalize(vec3(-0.50, -0.62, 0.60)) * 1.20, 0.25), 0.08);

    return closer(vec2(ground, GROUND), inhabitants(q));
  }

  vec3 normalAt(vec3 p) {
    vec2 e = vec2(1.0, -1.0) * 0.0025;

    return normalize(
      e.xyy * map(p + e.xyy).x +
      e.yyx * map(p + e.yyx).x +
      e.yxy * map(p + e.yxy).x +
      e.xxx * map(p + e.xxx).x
    );
  }

  /* Paint */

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

  // Colors are returned along with how much light they give off on their own
  vec4 paint(vec3 q, float material) {
    if (material == CAT) {
      // Two bright eyes, when the kitten looks our way
      vec3 c = catSpace(q);
      c.y /= 1.0 + uCatHop * 0.9;

      vec3 h = c - vec3(0.0, 1.03, 0.10);
      h.xy = vec2(h.x * cos(uCatLean) - h.y * sin(uCatLean), h.x * sin(uCatLean) + h.y * cos(uCatLean));

      vec3 gaze = normalize(vec3(abs(h.x), h.yz));
      float eye = smoothstep(0.972, 0.984, dot(gaze, normalize(vec3(0.40, 0.10, 1.0))));
      float blink = step(0.06, fract(uTime * 0.21 + uSeed));

      return mix(vec4(0.020, 0.024, 0.055, 0.0), vec4(mix(vec3(0.80, 0.90, 1.0), vec3(1.0), uTheme), 1.0), eye * blink);
    }

    if (material == GROUND) {
      // Mottled like a wash of watercolor
      float blotches = noise(q * 2.3 + uSeed * 7.0) * 0.65 + noise(q * 5.6 + uSeed * 3.0) * 0.35;

      vec3 color = mix(uBase * 0.80, uBase * 1.08 + 0.03, smoothstep(0.36, 0.62, blotches));
      color = mix(color, uAccent, smoothstep(0.62, 0.74, blotches) * 0.22);

      return vec4(color, 0.0);
    }

    if (material == BOX) {
      // Cardboard, with a strip of tape across the lid
      vec3 b = uKind == 9 ? q : turn(catSpace(q) - vec3(-0.70, 0.02 + 0.21 * uParcel, 0.26), 0.5);
      float width = uKind == 9 ? 0.11 : 0.045;
      float tape = 1.0 - smoothstep(width, width * 1.25, abs(b.x));

      return vec4(mix(vec3(0.80, 0.58, 0.38), vec3(0.95, 0.84, 0.64), tape), 0.0);
    }

    if (material == BULB)
      return vec4(mix(vec3(1.0, 0.84, 0.52), vec3(1.0, 0.96, 0.86), uTheme), 1.0 - uTheme * 0.7);

    if (material == RING) {
      float bands = 0.5 + 0.5 * sin(length(q.xz) * 60.0);
      return vec4(mix(uAccent, vec3(1.0), 0.15 + 0.25 * bands), 0.0);
    }

    if (material == LEAVES)
      return vec4(uAccent, 0.0);

    if (material == WOOD)
      return vec4(0.46, 0.31, 0.25, 0.0);

    if (material == WALL)
      return vec4(0.93, 0.88, 0.80, 0.0);

    if (material == ROOF || material == PAINT)
      return vec4(uAccent, 0.0);

    if (material == PETAL)
      return vec4(1.0, 0.80, 0.86, 0.0);

    return vec4(0.56, 0.58, 0.70, 0.0);
  }

  float shadowAt(vec3 p) {
    #ifdef SOFT_SHADOWS
      // Only what stands on the planet casts shadows: the ground shading
      // itself is taken care of by the direction it faces
      if (uKind == 9)
        return 1.0;

      float shade = 1.0;
      float t = 0.03;

      for (int i = 0; i < 12; i++) {
        float d = inhabitants((p + uLight * t) * uRotation).x;
        shade = min(shade, 7.0 * d / t);
        t += clamp(d, 0.03, 0.20);

        if (shade < 0.02 || t > 1.6)
          break;
      }

      return clamp(shade, 0.0, 1.0);
    #else
      return 1.0;
    #endif
  }

  // How enclosed a point is: crevices and contact points get darker
  float occlusionAt(vec3 p, vec3 normal) {
    float near = map(p + normal * 0.06).x / 0.06;
    float far = map(p + normal * 0.18).x / 0.18;

    return clamp(0.35 + 0.65 * min(near, far), 0.0, 1.0);
  }

  vec3 shade(vec3 p, float material) {
    vec3 normal = normalAt(p);
    vec4 surface = paint(p * uRotation, material);

    float facing = dot(normal, uLight);
    float occlusion = occlusionAt(p, normal);

    // A soft ramp rather than a hard terminator, as if the light wrapped
    // around the clay; the shadow side is tinted rather than blackened
    float light = smoothstep(-0.30, 0.80, facing);
    light *= mix(0.30, 1.0, shadowAt(p + normal * 0.02));

    vec3 sun = mix(vec3(0.90, 0.93, 1.0), vec3(1.0, 0.97, 0.91), uTheme);
    vec3 dusk = mix(vec3(0.17, 0.16, 0.40), vec3(0.60, 0.60, 0.82), uTheme);

    vec3 color = surface.rgb * mix(dusk, sun, light) * mix(0.55, 1.0, occlusion);

    // The edges catch the glow of the sky
    float rim = pow(1.0 - max(normal.z, 0.0), 3.0);
    vec3 glow = mix(vec3(0.40, 0.46, 1.0), vec3(1.0), uTheme);

    if (material == CAT) {
      // Black fur only shows by the blue light running along its outline,
      // like the one on the cat that watches from the foreground
      float side = smoothstep(-0.35, 0.65, dot(normal, normalize(vec3(-0.85, 0.35, 0.25))));
      color = surface.rgb + rim * side * mix(vec3(0.05, 0.22, 0.62), vec3(0.20, 0.26, 0.40), uTheme) * 1.5;
    } else {
      color += rim * glow * (0.10 + 0.22 * light);
    }

    return mix(color, surface.rgb, surface.a);
  }

  void main() {
    float reach = length(vPoint);
    if (reach > 1.95)
      discard;

    // The ray travels away from us, from the surface of a sphere that
    // contains everything to the other side of it
    float depth = sqrt(1.95 * 1.95 - reach * reach);
    vec3 origin = vec3(vPoint, depth);
    vec3 direction = vec3(0.0, 0.0, -1.0);

    float t = 0.0;
    float nearest = 1e3;
    float nearestT = 0.0;
    float material = GROUND;
    bool found = false;

    for (int i = 0; i < STEPS; i++) {
      vec2 hit = map(origin + direction * t);

      if (hit.x < nearest) {
        nearest = hit.x;
        nearestT = t;
        material = hit.y;
      }

      if (hit.x < uPixel * 0.4) {
        found = true;
        break;
      }

      t += hit.x;

      if (t > depth * 2.0)
        break;
    }

    // Rays that only graze a shape still cover part of their pixel: that's
    // what smooths the outlines
    float coverage = found ? 1.0 : 1.0 - smoothstep(0.0, uPixel * 1.5, nearest);

    vec4 color = vec4(0.0);

    if (coverage > 0.003) {
      vec3 p = origin + direction * (found ? t : nearestT);
      color = vec4(shade(p, material), 1.0) * coverage;
    }

    // Lamps shed a little light on the night around them
    if (uKind == 2) {
      vec3 bulb = uRotation * (normalize(vec3(0.80, 0.34, 0.50)) * 1.55);
      vec3 window = uRotation * (normalize(vec3(-0.62, 0.66, 0.42)) * 1.15 + vec3(0.03, -0.02, 0.175));

      float halo = 0.55 * exp(-dot(vPoint - bulb.xy, vPoint - bulb.xy) * 26.0) + 0.30 * exp(-dot(vPoint - window.xy, vPoint - window.xy) * 60.0);
      halo *= 1.0 - uTheme;

      color += vec4(vec3(1.0, 0.80, 0.48) * halo, halo * 0.15) * (1.0 - color.a * 0.6);
    }

    gl_FragColor = color * uOpacity;
  }
`;

/* ─────────────────────────── Parcel trails ─────────────────────────── */

export const TRAIL_VERTEX = /* glsl */`
  uniform vec2 uViewport;

  varying float vAlong;

  void main() {
    // x and y are CSS pixels; z is how far along the trajectory the point is
    vAlong = position.z;

    gl_Position = vec4(position.x / uViewport.x * 2.0 - 1.0, 1.0 - position.y / uViewport.y * 2.0, 0.0, 1.0);
  }
`;

/**
 * The thread a parcel leaves behind: stitched out as it flies, then let go.
 */
export const TRAIL_FRAGMENT = /* glsl */`
  uniform float uHead;
  uniform float uOpacity;
  uniform float uTheme;

  varying float vAlong;

  void main() {
    float behind = step(vAlong, uHead) * smoothstep(uHead - 0.75, uHead, vAlong);
    float stitch = step(fract(vAlong * 22.0), 0.55);

    float alpha = behind * stitch * uOpacity * mix(0.95, 0.70, uTheme);
    vec3 color = mix(vec3(0.78, 0.76, 1.0), vec3(0.30, 0.22, 0.62), uTheme);

    gl_FragColor = vec4(color * alpha, alpha);
  }
`;

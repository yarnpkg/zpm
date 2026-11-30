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
  #define CLOUD 13.0
  #define ROCK 14.0
  #define FLAG 15.0
  #define COLLAR 16.0
  #define TAG 17.0
  #define PINE 18.0

  // Where things stand on each kind of planet
  #define PINE_A normalize(vec3(-0.62, 0.70, 0.36))
  #define PINE_B normalize(vec3(-0.88, 0.30, 0.36))
  #define OAK normalize(vec3(0.72, 0.52, 0.46))
  #define BUSH normalize(vec3(0.90, 0.12, 0.42))
  #define HUT normalize(vec3(-0.60, 0.68, 0.42))
  #define LAMP normalize(vec3(0.80, 0.34, 0.50))
  #define SPRUCE normalize(vec3(-0.90, 0.22, 0.38))
  #define MAILBOX normalize(vec3(0.70, 0.52, 0.48))

  // What lives on the planet: 0 a garden, 1 rings and craters, 2 a hut and
  // its lamp, 3 a mailbox among flowers; 9 is a parcel on its own, in flight
  uniform int uKind;

  // Which cat lives there: 0 black, 1 long-haired tabby and white, 2 ginger
  // and white (with a collar), 3 mackerel tabby
  uniform int uCoat;
  uniform float uFluff;

  uniform mat3 uRotation;
  uniform vec3 uLight;
  uniform vec3 uBase;
  uniform vec3 uLand;
  uniform vec3 uAccent;
  uniform float uRelief;
  uniform float uSeed;
  uniform float uExtent;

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

  // Set by the paint functions: how shiny the surface just painted is
  float gloss;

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

  float sdEllipsoid(vec3 p, vec3 r) {
    return (length(p / r) - 1.0) * min(r.x, min(r.y, r.z));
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

  // Coordinates of a point in the frame of something standing on the
  // planet: across, up (from the ground), and toward us
  vec3 standing(vec3 q, vec3 dir) {
    vec3 side = normalize(cross(dir, vec3(0.0, 0.0, 1.0)));
    vec3 front = cross(side, dir);

    return vec3(dot(q, side), dot(q, dir) - 1.0, dot(q, front));
  }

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

  /* The kitten: sitting, about a unit and a half tall, facing +z */

  vec3 catSpace(vec3 q) {
    vec3 right = cross(uCatUp, uCatForward);
    vec3 o = q - uCatUp * (0.975 + uCatHop);
    vec3 c = vec3(dot(o, right), dot(o, uCatUp), dot(o, uCatForward)) / uCatSize;

    // Hopping stretches it a little, the way a spring would
    c.y /= 1.0 + uCatHop * 0.9;

    return c;
  }

  // The head leans toward whoever the kitten is talking to
  vec3 headSpace(vec3 c) {
    vec3 h = c - vec3(0.0, 1.07, 0.13);
    return vec3(h.x * cos(uCatLean) - h.y * sin(uCatLean), h.x * sin(uCatLean) + h.y * cos(uCatLean), h.z);
  }

  float sdInnerEar(vec3 hm) {
    return sdStick(vec3(hm.xy, hm.z * 1.7), vec3(0.185, 0.21, 0.13), vec3(0.295, 0.45, 0.06), 0.092, 0.004);
  }

  vec2 sdCat(vec3 c) {
    vec3 m = vec3(abs(c.x), c.yz);

    // Haunches and chest, front legs down to the paws, hind paws tucked in
    float body = smin(
      sdEllipsoid(c - vec3(0.0, 0.30, -0.12), vec3(0.37, 0.31, 0.38)),
      sdEllipsoid(c - vec3(0.0, 0.62, 0.05), vec3(0.265, 0.37, 0.25)),
      0.14
    );

    float leg = sdStick(m, vec3(0.13, 0.55, 0.17), vec3(0.135, 0.11, 0.30), 0.092, 0.072);
    leg = smin(leg, sdEllipsoid(m - vec3(0.135, 0.058, 0.35), vec3(0.088, 0.060, 0.118)), 0.04);

    body = smin(body, leg, 0.05);
    body = smin(body, sdEllipsoid(m - vec3(0.31, 0.058, 0.13), vec3(0.10, 0.062, 0.175)), 0.06);

    // Long hair gathers into a ruff on the chest
    if (uFluff > 0.5)
      body = smin(body, sdEllipsoid(c - vec3(0.0, 0.67, 0.20), vec3(0.30, 0.30, 0.20)), 0.08);

    // Skull, cheeks, muzzle, nose, and the bulge of the eyes
    vec3 h = headSpace(c);
    vec3 hm = vec3(abs(h.x), h.yz);

    float head = sdEllipsoid(h, vec3(0.335, 0.285, 0.295));
    head = smin(head, sdSphere(hm - vec3(0.19 + 0.04 * uFluff, -0.085 - 0.03 * uFluff, 0.07), 0.155 + 0.03 * uFluff), 0.09);
    head = smin(head, sdEllipsoid(h - vec3(0.0, -0.10, 0.245), vec3(0.135, 0.095, 0.11)), 0.05);
    head = smin(head, sdSphere(h - vec3(0.0, -0.052, 0.348), 0.03), 0.012);
    head = smin(head, sdSphere(hm - vec3(0.130, 0.035, 0.215), 0.080), 0.012);

    // ...and tufts on the cheeks, for those who have the fur for it
    if (uFluff > 0.5)
      head = smin(head, sdStick(hm, vec3(0.24, -0.11, 0.05), vec3(0.42, -0.23, -0.02), 0.095, 0.018), 0.05);

    // Ears are thin shells, hollowed out from the front
    vec3 e = vec3(hm.xy, hm.z * 1.7);
    float ear = sdStick(e, vec3(0.18, 0.17, -0.03), vec3(0.305, 0.50, -0.10), 0.135, 0.012);
    ear = smax(ear, -sdInnerEar(hm), 0.02) / 1.7;

    body = smin(body, smin(head, ear, 0.03), 0.05);

    // The tail curls around the side, and its tip never quite rests
    float girth = 1.0 + 0.8 * uFluff;
    float sway = sin(uTime * 1.9 + uSeed * 9.0) * 0.12;

    vec3 t1 = vec3(0.46, 0.10, -0.46);
    vec3 t2 = vec3(0.66, 0.26, -0.24);
    vec3 t3 = vec3(0.64 + sway, 0.62, -0.12);

    float tail = sdStick(c, vec3(0.08, 0.14, -0.44), t1, 0.090 * girth, 0.082 * girth);
    tail = smin(tail, sdStick(c, t1, t2, 0.082 * girth, 0.072 * girth), 0.05);
    tail = smin(tail, sdStick(c, t2, t3, 0.072 * girth, 0.050 * girth), 0.05);

    body = smin(body, tail, 0.06);

    // Long fur doesn't have a clean outline
    if (uFluff > 0.5)
      body -= 0.016 * (0.5 + 0.5 * sin(c.x * 17.0 + sin(c.y * 9.0) * 2.0) * sin(c.y * 21.0 + 1.0) * sin(c.z * 16.0 + 2.0));

    vec2 hit = vec2(body * 0.8, CAT);

    if (uCoat == 2) {
      // A collar around the neck, with its tag and bell hanging in front
      vec3 n = c - vec3(0.0, 0.795, 0.10);
      n = vec3(n.x, n.y * 0.95 + n.z * 0.31, n.z * 0.95 - n.y * 0.31);

      hit = closer(hit, vec2(length(vec2(length(n.xz) - 0.232, n.y)) - 0.030, COLLAR));
      hit = closer(hit, vec2(sdEllipsoid(c - vec3(-0.01, 0.675, 0.318), vec3(0.060, 0.060, 0.020)), TAG));
      hit = closer(hit, vec2(sdSphere(c - vec3(0.065, 0.715, 0.305), 0.028), TAG));
    }

    return hit;
  }

  /* The ground */

  // Where the ground rises: continents on most planets, bands on the
  // ringed one. Smooth enough to be used as a height
  float landMask(vec3 q) {
    if (uKind == 1)
      return smoothstep(-0.1, 0.3, sin(q.y * 8.5 + sin(q.x * 3.1 + uSeed * 5.0) * 0.8 + sin(q.z * 2.3) * 0.6));

    vec3 s = q * 2.5 + uSeed * 17.0;

    float f = sin(s.x) * sin(s.y * 1.13 + 1.7) * sin(s.z * 0.91 + 4.1);
    f += 0.5 * sin(s.x * 2.2 + 2.0) * sin(s.y * 2.05) * sin(s.z * 2.4 + 1.0);

    // Whoever stands on the planet stands on firm ground
    f += 0.9 * exp(-7.0 * dot(q - uCatUp, q - uCatUp));

    if (uKind == 0) {
      f += 0.9 * exp(-6.0 * dot(q - PINE_A, q - PINE_A)) + 0.8 * exp(-9.0 * dot(q - PINE_B, q - PINE_B));
      f += 0.9 * exp(-7.0 * dot(q - OAK, q - OAK)) + 0.7 * exp(-10.0 * dot(q - BUSH, q - BUSH));
    } else if (uKind == 2) {
      f += 1.0 * exp(-5.0 * dot(q - HUT, q - HUT)) + 0.8 * exp(-9.0 * dot(q - LAMP, q - LAMP)) + 0.7 * exp(-10.0 * dot(q - SPRUCE, q - SPRUCE));
    } else if (uKind == 3) {
      f += 0.9 * exp(-7.0 * dot(q - MAILBOX, q - MAILBOX));
    }

    return smoothstep(0.04, 0.12, f);
  }

  // A bowl dug into the ground, with the rim of what was thrown out of it
  float crater(float ground, vec3 q, vec3 dir, float size) {
    float along = dot(q, dir);
    float radial = length(q - dir * along);
    float rim = length(vec2(radial - size, along - sqrt(1.0 - size * size) - uRelief * 0.5)) - size * 0.17;

    ground = smax(ground, -sdSphere(q - dir * (1.0 + size * 0.62), size), size * 0.22);

    return smin(ground, rim, size * 0.22);
  }

  float sdGround(vec3 q) {
    float r = length(q);
    if (r > 1.22)
      return r - 1.12;

    float ground = r - 1.0 - uRelief * landMask(q);

    if (uKind == 1) {
      ground = crater(ground, q, normalize(vec3(0.36, -0.32, 0.87)), 0.24);
      ground = crater(ground, q, normalize(vec3(-0.56, 0.12, 0.82)), 0.15);
      ground = crater(ground, q, normalize(vec3(-0.20, -0.74, 0.64)), 0.12);
    } else if (uKind == 3) {
      ground = crater(ground, q, normalize(vec3(-0.30, -0.42, 0.86)), 0.20);
      ground = crater(ground, q, normalize(vec3(0.48, -0.66, 0.58)), 0.13);
    }

    return ground * 0.85;
  }

  /* What stands on the planets */

  // A cone standing on its base, in the frame returned by 'standing'
  float sdCone(vec3 p, float base, float tip, float radius) {
    float cone = sdStick(p, vec3(0.0, base, 0.0), vec3(0.0, tip, 0.0), radius, radius * 0.04);
    return smax(cone, base - p.y, radius * 0.12);
  }

  // Tiers of branches, each smaller than the one below
  vec2 pine(vec3 q, vec3 dir, float size) {
    vec2 hit = vec2(sdStick(q, dir * 0.96, dir * (1.0 + 0.24 * size), 0.045 * size, 0.035 * size), WOOD);
    vec3 p = standing(q, dir);

    float needles = sdCone(p, 0.14 * size, 0.46 * size, 0.23 * size);
    needles = min(needles, sdCone(p, 0.32 * size, 0.62 * size, 0.18 * size));
    needles = min(needles, sdCone(p, 0.49 * size, 0.80 * size, 0.13 * size));

    return closer(hit, vec2(needles, PINE));
  }

  vec2 oak(vec3 q, vec3 dir, float size) {
    vec2 hit = vec2(sdStick(q, dir * 0.96, dir * (1.0 + 0.34 * size), 0.055 * size, 0.038 * size), WOOD);

    vec3 crown = q - dir * (1.0 + 0.52 * size);
    float leaves = sdSphere(crown, 0.22 * size);
    leaves = smin(leaves, sdSphere(crown - vec3(0.15, 0.08, 0.06) * size, 0.16 * size), 0.05 * size);
    leaves = smin(leaves, sdSphere(crown - vec3(-0.14, 0.05, 0.09) * size, 0.15 * size), 0.05 * size);
    leaves = smin(leaves, sdSphere(crown - vec3(0.02, 0.17, -0.02) * size, 0.15 * size), 0.05 * size);
    leaves = smin(leaves, sdSphere(crown - vec3(0.03, -0.04, 0.17) * size, 0.13 * size), 0.05 * size);

    return closer(hit, vec2(leaves, LEAVES));
  }

  vec2 flower(vec3 q, vec3 dir, float size) {
    vec2 stem = vec2(sdStick(q, dir * 0.97, dir * (1.0 + 0.19 * size), 0.016, 0.013), LEAVES);
    return closer(stem, vec2(sdEllipsoid(standing(q, dir) - vec3(0.0, 0.22 * size, 0.0), vec3(0.075, 0.045, 0.075) * size), PETAL));
  }

  float boulder(vec3 q, vec3 dir, float size) {
    vec3 p = turn(standing(q, dir) - vec3(0.0, size * 0.3, 0.0), size * 40.0);
    return smax(sdSphere(p, size), sdBox(p, vec3(size * 0.82, size * 0.70, size * 0.78), size * 0.12), size * 0.2);
  }

  vec3 ringSpace(vec3 q) {
    vec3 r = vec3(q.x, q.y * 0.94 + q.z * 0.34, q.z * 0.94 - q.y * 0.34);
    return vec3(r.x * 0.97 - r.y * 0.24, r.y * 0.97 + r.x * 0.24, r.z);
  }

  vec2 props(vec3 q) {
    vec2 hit = vec2(1e3, GROUND);

    if (uKind == 0) {
      hit = closer(hit, pine(q, PINE_A, 1.0));
      hit = closer(hit, pine(q, PINE_B, 0.66));
      hit = closer(hit, oak(q, OAK, 0.80));
      hit = closer(hit, vec2(smin(sdSphere(q - BUSH * 1.05, 0.10), sdSphere(q - BUSH * 1.04 - vec3(0.0, 0.10, 0.04), 0.075), 0.04), LEAVES));

      // Clouds drift around the equator, each a few puffs stuck together
      for (int i = 0; i < 3; i++) {
        float angle = uTime * 0.11 + float(i) * 2.09 + uSeed * 6.0;
        vec3 center = normalize(vec3(cos(angle), 0.16 * sin(angle * 2.0 + float(i)) - 0.22, sin(angle))) * 1.34;
        vec3 along = normalize(vec3(-sin(angle), 0.0, cos(angle)));

        float cloud = sdSphere(q - center, 0.085);
        cloud = smin(cloud, sdSphere(q - center - along * 0.10, 0.066), 0.04);
        cloud = smin(cloud, sdSphere(q - center + along * 0.11, 0.058), 0.04);

        hit = closer(hit, vec2(cloud, CLOUD));
      }
    } else if (uKind == 1) {
      // Two flat rings, tilted so that they show their face, and a little
      // moon keeping the gap between them clear
      vec3 r = ringSpace(q);
      float radial = length(r.xz);
      float rings = max(min(abs(radial - 1.38) - 0.085, abs(radial - 1.655) - 0.105), abs(r.y) - 0.013);

      float angle = uTime * 0.22 + uSeed * 6.0;

      hit = closer(hit, vec2(rings, RING));
      hit = closer(hit, vec2(sdSphere(r - vec3(cos(angle), 0.0, sin(angle)) * 1.508, 0.05), ROCK));
    } else if (uKind == 2) {
      // A round hut with a pointed roof, a chimney and a lit window...
      vec3 home = standing(q, HUT);

      hit = closer(hit, vec2(smax(length(home.xz) - 0.20, abs(home.y - 0.14) - 0.20, 0.02), WALL));
      hit = closer(hit, vec2(sdCone(home, 0.31, 0.72, 0.30), ROOF));
      hit = closer(hit, vec2(sdBox(home - vec3(-0.13, 0.56, -0.02), vec3(0.042, 0.13, 0.042), 0.012), ROCK));
      hit = closer(hit, vec2(sdSphere(home - vec3(-0.095, 0.16, 0.172), 0.052), BULB));

      // ...whose smoke rises in puffs that swell as they thin out
      for (int i = 0; i < 3; i++) {
        float life = fract(uTime * 0.16 + float(i) / 3.0);
        vec3 puff = vec3(-0.13 + 0.05 * sin(life * 5.0 + float(i)), 0.72 + life * 0.26, -0.02);

        hit = closer(hit, vec2(sdSphere(home - puff, (0.035 + 0.045 * life) * (1.0 - smoothstep(0.75, 1.0, life))), CLOUD));
      }

      // ...a lamp post to find the way back, and a spruce for company
      vec3 lamp = standing(q, LAMP);

      hit = closer(hit, vec2(sdStick(lamp, vec3(0.0, -0.03, 0.0), vec3(0.0, 0.44, 0.0), 0.026, 0.020), METAL));
      hit = closer(hit, vec2(sdCone(lamp, 0.585, 0.68, 0.095), METAL));
      hit = closer(hit, vec2(sdSphere(lamp - vec3(0.0, 0.51, 0.0), 0.082), BULB));

      hit = closer(hit, pine(q, SPRUCE, 0.62));
    } else if (uKind == 3) {
      // A mailbox with its flag up: something is waiting to be picked up
      vec3 box = standing(q, MAILBOX);

      hit = closer(hit, vec2(sdStick(box, vec3(0.0, -0.03, 0.0), vec3(0.0, 0.32, 0.0), 0.030, 0.028), WOOD));
      hit = closer(hit, vec2(sdBox(box - vec3(0.0, 0.41, 0.02), vec3(0.14, 0.105, 0.20), 0.085), PAINT));
      hit = closer(hit, vec2(sdBox(box - vec3(0.155, 0.52, 0.08), vec3(0.012, 0.085, 0.055), 0.008), FLAG));

      hit = closer(hit, flower(q, normalize(vec3(-0.80, 0.42, 0.42)), 1.5));
      hit = closer(hit, flower(q, normalize(vec3(-0.60, 0.22, 0.77)), 1.2));
      hit = closer(hit, flower(q, normalize(vec3(-0.93, 0.10, 0.34)), 1.35));
      hit = closer(hit, flower(q, normalize(vec3(-0.40, 0.62, 0.68)), 1.1));

      float rocks = boulder(q, normalize(vec3(0.22, 0.30, 0.93)), 0.10);
      rocks = min(rocks, boulder(q, normalize(vec3(0.42, 0.20, 0.88)), 0.065));
      rocks = min(rocks, boulder(q, normalize(vec3(0.96, 0.02, 0.28)), 0.085));

      hit = closer(hit, vec2(rocks, ROCK));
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
    float catBound = (length(c - vec3(0.14, 0.80, -0.06)) - 1.16) * uCatSize;

    if (catBound < 0.22) {
      vec2 cat = sdCat(c);
      hit = closer(hit, vec2(cat.x * uCatSize, cat.y));

      if (uParcel > 0.01) {
        vec3 b = turn(c - vec3(-0.74, 0.02 + 0.21 * uParcel, 0.28), 0.5);
        hit = closer(hit, vec2(sdBox(b, vec3(0.25, 0.20, 0.25) * uParcel, 0.035 * uParcel) * uCatSize, BOX));
      }
    } else {
      hit = closer(hit, vec2(catBound, CAT));
    }

    float reach = uKind == 0 ? 1.82 : uKind == 2 ? 1.96 : 1.62;
    float propBound = uKind == 1 ? max(abs(length(q) - 1.56) - 0.26, 0.0) : length(q) - reach;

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

    return closer(vec2(sdGround(q), GROUND), inhabitants(q));
  }

  vec3 normalAt(vec3 p) {
    vec2 e = vec2(1.0, -1.0) * max(0.0018, uPixel * 0.6);

    return normalize(
      e.xyy * map(p + e.xyy).x +
      e.yyx * map(p + e.yyx).x +
      e.yxy * map(p + e.yxy).x +
      e.xxx * map(p + e.xxx).x
    );
  }

  /* Paint */

  // The coat of each cat, as seen by day; at night they're all black
  vec3 paintCat(vec3 q, out float glow) {
    vec3 c = catSpace(q);
    vec3 h = headSpace(c);
    vec3 hm = vec3(abs(h.x), h.yz);

    float onHead = smoothstep(0.80, 0.88, c.y) * step(length(h), 0.80);
    float face = smoothstep(0.08, 0.16, h.z);
    float grain = noise(c * 3.2 + uSeed * 11.0);
    float warp = noise(c * 5.0 + 3.0) * 2.4;

    // Tabby markings: bands down the flanks, lines over the crown, and the
    // streaks that run back from the corner of the eyes
    float flanks = smoothstep(0.15, 0.65, sin(c.y * 25.0 + c.z * 9.0 - abs(c.x) * 4.0 + warp));
    float crown = smoothstep(0.1, 0.6, sin(hm.x * 52.0 + warp * 0.6)) * smoothstep(0.07, 0.17, h.y);
    float cheeks = smoothstep(0.2, 0.7, sin(h.y * 46.0 + hm.x * 14.0 + warp * 0.5)) * smoothstep(0.21, 0.27, hm.x) * smoothstep(-0.13, -0.07, h.y) * (1.0 - smoothstep(0.05, 0.12, h.y));
    float stripes = mix(flanks, max(crown, cheeks), onHead);

    // Where coats tend to be white
    float muzzle = (1.0 - smoothstep(0.125, 0.165, length((h - vec3(0.0, -0.105, 0.24)) * vec3(1.0, 1.25, 1.0)))) * onHead;
    float front = smoothstep(0.02, 0.12, c.z) * (1.0 - onHead);
    float socks = (1.0 - smoothstep(0.10, 0.17, c.y)) * (1.0 - onHead);

    vec3 white = vec3(0.97, 0.96, 0.94);
    vec3 fur = vec3(0.065, 0.065, 0.085);
    vec3 iris = vec3(0.92, 0.72, 0.22);
    vec3 nose = vec3(0.16, 0.13, 0.14);
    float patches = 0.0;

    if (uCoat == 1) {
      // Brown tabby warmed with ginger, white blaze, ruff and paws
      fur = mix(vec3(0.38, 0.28, 0.20), vec3(0.72, 0.49, 0.29), smoothstep(0.35, 0.70, grain));
      fur = mix(fur, vec3(0.12, 0.09, 0.07), stripes * 0.8);

      float blaze = (1.0 - smoothstep(0.03, 0.06, abs(h.x - 0.012))) * smoothstep(-0.14, -0.04, h.y) * (1.0 - smoothstep(0.17, 0.27, h.y)) * face * onHead;
      float ruff = front * (1.0 - smoothstep(0.25, 0.34, abs(c.x))) * smoothstep(0.30, 0.44, c.y);

      patches = max(max(muzzle, blaze), max(ruff, socks));
      iris = vec3(0.52, 0.78, 0.66);
      nose = vec3(0.95, 0.66, 0.68);
    } else if (uCoat == 2) {
      // Ginger over white: the white runs up the face in a wedge, and down
      // the chest to the legs
      fur = mix(vec3(0.87, 0.47, 0.16), vec3(0.96, 0.64, 0.30), stripes * 0.55);

      float wedge = (1.0 - smoothstep(-0.02, 0.02, hm.x - (0.215 - 0.72 * (h.y + 0.10)))) * face * onHead;
      float jaw = (1.0 - smoothstep(-0.11, -0.06, h.y)) * face * onHead;
      float chest = smoothstep(-0.06, 0.06, c.z - 0.5 * abs(c.x) + 0.05) * (1.0 - onHead) * (1.0 - smoothstep(0.82, 0.92, c.y));

      patches = max(max(muzzle, wedge), max(jaw, max(chest, socks)));

      // ...save for the ginger smudge it wears next to its nose
      patches *= smoothstep(0.022, 0.032, length(h - vec3(0.034, -0.088, 0.335)));

      iris = vec3(0.90, 0.62, 0.20);
      nose = vec3(0.96, 0.68, 0.68);
    } else if (uCoat == 3) {
      // Mackerel tabby: no white, only a paler muzzle and chin
      fur = mix(vec3(0.54, 0.46, 0.36), vec3(0.42, 0.35, 0.28), grain);
      fur = mix(fur, vec3(0.11, 0.09, 0.08), stripes * 0.9);
      fur = mix(fur, vec3(0.80, 0.72, 0.60), muzzle * 0.75);

      iris = vec3(0.72, 0.78, 0.30);
      nose = vec3(0.62, 0.38, 0.34);
    }

    vec3 color = mix(fur, white, patches);

    // Skin shows inside the ears
    color = mix(color, mix(vec3(0.95, 0.70, 0.70), fur, uCoat == 0 ? 0.8 : 0.25), (1.0 - smoothstep(0.0, 0.035, sdInnerEar(hm))) * onHead);

    color = mix(color, nose, (1.0 - smoothstep(0.026, 0.034, length((h - vec3(0.0, -0.052, 0.348)) * vec3(1.0, 1.2, 1.0)))) * onHead);

    // Eyes: a dark outline, the iris, a slit of a pupil, and a glint
    vec2 eye = vec2(hm.x - 0.130, h.y - 0.035);
    float lids = step(0.07, fract(uTime * 0.19 + uSeed * 3.0)) * face * onHead;

    float outline = 1.0 - smoothstep(0.078, 0.086, length(eye));
    float open = 1.0 - smoothstep(0.068, 0.076, length(eye));
    float pupil = 1.0 - smoothstep(0.026, 0.038, length(eye * vec2(1.7, 0.85)));
    float glint = 1.0 - smoothstep(0.012, 0.020, length(eye - vec2(-0.024 * sign(h.x), 0.028)));

    color = mix(color, vec3(0.07, 0.05, 0.05), outline * face * onHead * 0.85);
    color = mix(color, mix(mix(iris, vec3(0.02), pupil), vec3(1.0), glint), open * lids);

    glow = open * lids * 0.45;
    gloss = open * lids;

    return color;
  }

  // Colors are returned along with how much light they give off on their own
  vec4 paint(vec3 q, float material) {
    gloss = 0.0;

    if (material == CAT || material == COLLAR || material == TAG) {
      float glow = 0.0;
      vec3 day = paintCat(q, glow);

      if (material == COLLAR)
        day = vec3(0.07, 0.07, 0.08);

      if (material == TAG)
        day = vec3(0.88, 0.86, 0.80);

      // By night there's nothing to see of them but their outline
      return vec4(mix(vec3(0.020, 0.024, 0.055), day, uTheme), material == CAT ? glow * uTheme : 0.0);
    }

    if (material == GROUND) {
      float land = landMask(q);
      float wash = noise(q * 3.6 + uSeed * 7.0) * 0.6 + noise(q * 8.0 + uSeed * 3.0) * 0.4;

      vec3 low = uBase * (0.84 + 0.26 * wash);
      vec3 high = uLand * (0.86 + 0.24 * wash);
      vec3 color = mix(low, high, land);

      // Seas are glossy and lighter along the shore; the bands of the
      // ringed planet are neither sea nor land
      if (uKind != 1) {
        color = mix(color, vec3(1.0), land * (1.0 - land) * 1.1);
        gloss = (1.0 - land) * (uKind == 3 ? 0.0 : 0.55);
      }

      return vec4(color, 0.0);
    }

    if (material == BOX) {
      // Cardboard, with a strip of tape across the lid
      vec3 b = uKind == 9 ? q : turn(catSpace(q) - vec3(-0.74, 0.02 + 0.21 * uParcel, 0.28), 0.5);
      float width = uKind == 9 ? 0.11 : 0.045;
      float tape = 1.0 - smoothstep(width, width * 1.25, abs(b.x));

      return vec4(mix(vec3(0.80, 0.58, 0.38), vec3(0.95, 0.84, 0.64), tape), 0.0);
    }

    if (material == BULB)
      return vec4(mix(vec3(1.0, 0.84, 0.52), vec3(1.0, 0.96, 0.86), uTheme), 1.0 - uTheme * 0.7);

    if (material == RING) {
      float bands = 0.5 + 0.5 * sin(length(ringSpace(q).xz) * 70.0);
      return vec4(mix(uAccent, vec3(1.0), 0.12 + 0.28 * bands), 0.0);
    }

    if (material == WALL) {
      // A door, and planks around it
      vec3 home = standing(q, HUT);
      float door = (1.0 - smoothstep(0.048, 0.058, abs(home.x - 0.07))) * (1.0 - smoothstep(0.19, 0.21, home.y)) * step(0.0, home.z);
      float planks = 0.94 + 0.06 * step(0.5, fract(atan(home.x, home.z) * 5.0));

      return vec4(mix(vec3(0.94, 0.89, 0.80) * planks, vec3(0.45, 0.29, 0.22), door), 0.0);
    }

    if (material == PETAL) {
      // Yellow hearts, petals of whatever shade the seed came up with
      return vec4(mix(vec3(1.0, 0.74, 0.84), vec3(1.0, 0.90, 0.60), step(1.21, length(q) - 0.02 * sin(dot(q, vec3(31.0, 17.0, 23.0))))), 0.0);
    }

    if (material == METAL) {
      gloss = 0.6;
      return vec4(0.42, 0.44, 0.56, 0.0);
    }

    if (material == LEAVES)
      return vec4(uAccent * (0.88 + 0.24 * noise(q * 14.0)), 0.0);

    if (material == PINE)
      return vec4(vec3(0.20, 0.56, 0.46) * (0.84 + 0.30 * noise(q * 16.0)), 0.0);

    if (material == CLOUD)
      return vec4(mix(vec3(0.80, 0.84, 1.0), vec3(1.0), uTheme), 0.12);

    if (material == ROCK)
      return vec4(vec3(0.58, 0.56, 0.66) * (0.85 + 0.3 * noise(q * 9.0)), 0.0);

    if (material == FLAG)
      return vec4(0.95, 0.36, 0.36, 0.0);

    if (material == WOOD)
      return vec4(0.46, 0.31, 0.25, 0.0);

    // Roofs, and anything else that got a coat of paint
    return vec4(uAccent, 0.0);
  }

  float shadowAt(vec3 p) {
    #ifdef SOFT_SHADOWS
      // Only what stands on the planet casts shadows: the ground shading
      // itself is taken care of by the direction it faces
      if (uKind == 9)
        return 1.0;

      float shade = 1.0;
      float t = 0.03;

      for (int i = 0; i < 14; i++) {
        float d = inhabitants((p + uLight * t) * uRotation).x;
        shade = min(shade, 7.0 * d / t);
        t += clamp(d, 0.025, 0.18);

        if (shade < 0.02 || t > 1.7)
          break;
      }

      return clamp(shade, 0.0, 1.0);
    #else
      return 1.0;
    #endif
  }

  // How enclosed a point is: crevices and contact points get darker
  float occlusionAt(vec3 p, vec3 normal) {
    float near = map(p + normal * 0.05).x / 0.05;
    float far = map(p + normal * 0.16).x / 0.16;

    return clamp(0.30 + 0.70 * min(near, far), 0.0, 1.0);
  }

  vec3 shade(vec3 p, float material) {
    vec3 normal = normalAt(p);
    vec4 surface = paint(p * uRotation, material);

    bool furry = material == CAT || material == COLLAR || material == TAG;

    float facing = dot(normal, uLight);
    float occlusion = occlusionAt(p, normal);

    // A soft ramp rather than a hard terminator, as if the light wrapped
    // around the clay; the shadow side is tinted rather than blackened
    float light = smoothstep(-0.30, 0.80, facing);
    light *= mix(0.30, 1.0, shadowAt(p + normal * 0.02));

    vec3 sun = mix(vec3(0.90, 0.93, 1.0), vec3(1.0, 0.97, 0.91), uTheme);
    vec3 dusk = mix(vec3(0.17, 0.16, 0.40), vec3(0.58, 0.58, 0.80), uTheme);

    vec3 color = surface.rgb * mix(dusk, sun, light) * mix(0.50, 1.0, occlusion);

    // A highlight where the light bounces straight back at us
    float shine = pow(max(dot(normal, normalize(uLight + vec3(0.0, 0.0, 1.0))), 0.0), 36.0);
    color += shine * gloss * light * sun * 0.7;

    // The edges catch the glow of the sky
    float rim = pow(1.0 - max(normal.z, 0.0), 3.0);

    if (furry) {
      // By day, fur is soft at the edges; by night it only shows by the
      // blue light running along its outline, like the one on the cat
      // that watches from the foreground
      float side = smoothstep(-0.35, 0.65, dot(normal, normalize(vec3(-0.85, 0.35, 0.25))));

      vec3 day = color + rim * surface.rgb * 0.45 + rim * 0.05;
      vec3 night = surface.rgb + rim * side * vec3(0.05, 0.22, 0.62) * 1.5;

      color = mix(night, day, uTheme);
    } else {
      color += rim * mix(vec3(0.40, 0.46, 1.0), vec3(1.0), uTheme) * (0.10 + 0.22 * light);
    }

    return mix(color, surface.rgb, surface.a);
  }

  void main() {
    float reach = length(vPoint);
    if (reach > uExtent)
      discard;

    // The ray travels away from us, from the surface of a sphere that
    // contains everything to the other side of it
    float depth = sqrt(uExtent * uExtent - reach * reach);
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
      vec3 bulb = uRotation * (LAMP * 1.51);
      vec3 window = uRotation * (HUT * 1.14);

      float halo = 0.55 * exp(-dot(vPoint - bulb.xy, vPoint - bulb.xy) * 26.0) + 0.22 * exp(-dot(vPoint - window.xy, vPoint - window.xy) * 40.0);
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

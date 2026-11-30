import type {SkyQuality}                                            from './quality';
import {TRAIL_FRAGMENT, TRAIL_VERTEX, WORLD_FRAGMENT, WORLD_VERTEX} from './world-shaders';

import {
  BufferAttribute,
  BufferGeometry,
  CustomBlending,
  DoubleSide,
  DynamicDrawUsage,
  Euler,
  Group,
  Line,
  Matrix3,
  Matrix4,
  Mesh,
  OneFactor,
  OneMinusSrcAlphaFactor,
  Quaternion,
  ShaderMaterial,
  Vector2,
  Vector3,
} from 'three';

/**
 * A handful of tiny planets, each home to a kitten, floating around the cat
 * of the hero. Every now and then one of them tosses a parcel to another:
 * that's all a package manager does, after all.
 */

type Triplet = [number, number, number];

interface WorldDefinition {
  // What stands on the planet (see the shader for the list)
  kind: number;

  // Colors of the low ground, of the high ground, and of what stands on it
  base: Triplet;
  land: Triplet;
  accent: Triplet;

  // How much the high ground rises above the low one, in planet radii
  relief: number;

  // Center and radius, in units of the stage the worlds are laid out in;
  // the second layout is for stages too narrow for the first one
  wide: Triplet;
  compact: Triplet;

  // Where the kitten sits, how big it is compared to its planet, and which
  // coat it wears by day (see the shader for the list)
  catUp: Triplet;
  catSize: number;
  coat: number;
  longHaired: boolean;

  // How much the world shifts with the pointer; nearer ones move more
  depth: number;
}

const WORLDS: Array<WorldDefinition> = [{
  // A garden world: seas, wooded continents, and clouds going around
  kind: 0,
  base: [0.46, 0.54, 0.96],
  land: [0.62, 0.86, 0.66],
  accent: [0.42, 0.82, 0.62],
  relief: 0.045,
  wide: [0.875, 0.10, 0.185],
  compact: [0.86, 0.08, 0.185],
  catUp: [0.10, 0.93, 0.36],
  catSize: 0.50,
  coat: 1,
  longHaired: true,
  depth: 1.0,
}, {
  // A banded world with its rings, its craters and its shepherd moon
  kind: 1,
  base: [0.93, 0.56, 0.62],
  land: [0.99, 0.76, 0.72],
  accent: [1.0, 0.84, 0.62],
  relief: 0.012,
  wide: [0.07, -0.05, 0.122],
  compact: [0.10, 0.0, 0.112],
  catUp: [-0.06, 0.90, 0.43],
  catSize: 0.62,
  coat: 3,
  longHaired: false,
  depth: 0.6,
}, {
  // A homestead: a hut with smoke coming out of it, a lamp, a spruce
  kind: 2,
  base: [0.34, 0.70, 0.76],
  land: [0.78, 0.88, 0.62],
  accent: [0.98, 0.50, 0.44],
  relief: 0.04,
  wide: [-0.25, 0.40, 0.105],
  compact: [-0.05, 0.43, 0.09],
  catUp: [0.14, 0.92, 0.37],
  catSize: 0.64,
  coat: 2,
  longHaired: false,
  depth: 0.8,
}, {
  // A desert outpost where the mail gets picked up
  kind: 3,
  base: [0.95, 0.76, 0.50],
  land: [0.99, 0.88, 0.66],
  accent: [0.56, 0.50, 0.98],
  relief: 0.03,
  wide: [0.40, -0.17, 0.086],
  compact: [0.44, -0.13, 0.072],
  catUp: [-0.26, 0.88, 0.40],
  catSize: 0.66,
  coat: 0,
  longHaired: false,
  depth: 0.45,
}];

// Half-size of the quad a parcel is traced in, in units of its own size
const PARCEL_EXTENT = 1.95;

// A world's quad has to hold whatever sticks out of the planet, the kitten
// first: the taller it is, the more room it needs above the ground
function worldExtent(definition: WorldDefinition) {
  return Math.max(2.0, 1.12 + definition.catSize * 1.72);
}

const MAX_FLIGHTS = 3;
const TRAIL_POINTS = 40;

const HOP_DURATION = 0.5;
const PARCEL_REST = 2.6;

function clamp01(t: number) {
  return Math.min(1, Math.max(0, t));
}

function easeOutBack(t: number) {
  const overshoot = 1.70158;
  return 1 + (overshoot + 1) * Math.pow(t - 1, 3) + overshoot * Math.pow(t - 1, 2);
}

function easeInOutSine(t: number) {
  return 0.5 - 0.5 * Math.cos(Math.PI * t);
}

function worldMaterial(quality: SkyQuality, uniforms: ShaderMaterial[`uniforms`]) {
  const defines: Record<string, string | number> = {STEPS: quality.worldSteps};
  if (quality.worldShadows)
    defines.SOFT_SHADOWS = ``;

  return new ShaderMaterial({
    vertexShader: WORLD_VERTEX,
    fragmentShader: WORLD_FRAGMENT,
    defines,
    uniforms,
    side: DoubleSide,
    transparent: true,
    depthTest: false,
    depthWrite: false,
    blending: CustomBlending,
    blendSrc: OneFactor,
    blendDst: OneMinusSrcAlphaFactor,
    blendSrcAlpha: OneFactor,
    blendDstAlpha: OneMinusSrcAlphaFactor,
  });
}

interface World {
  definition: WorldDefinition;
  mesh: Mesh<BufferGeometry, ShaderMaterial>;

  center: Vector2;
  radius: number;
  rotation: Matrix3;
  up: Vector3;

  // Where parcels leave from (above the kitten's head) and where they land
  // (on the ground beside it), on screen
  launchPoint: Vector2;
  landingPoint: Vector2;

  phase: number;
  hopStart: number;
  parcelStart: number;
  lookTarget: number;
  look: number;
  lastPoke: number;
}

interface Flight {
  mesh: Mesh<BufferGeometry, ShaderMaterial>;
  trail: Line<BufferGeometry, ShaderMaterial>;
  positions: BufferAttribute;
  center: Vector2;
  rotation: Matrix3;
  axis: Vector3;

  active: boolean;
  from: number;
  to: number;
  age: number;
  duration: number;

  // Once the parcel has landed, its trail lingers for a moment
  landed: number;
}

export interface WorldsOptions {
  quality: SkyQuality;
  viewport: Vector2;
  pixelRatio: {value: number};
  theme: {value: number};
  time: {value: number};
  animated: boolean;
}

export interface Stage {
  left: number;
  top: number;
  size: number;
}

export interface Worlds {
  object: Group;
  update: (dt: number, elapsed: number, stage: Stage, pointer: Vector2 | null, drift: Vector2) => void;
  dispose: () => void;
}

export function createWorlds({quality, viewport, pixelRatio, theme, time, animated}: WorldsOptions): Worlds {
  const object = new Group();

  const quad = new BufferGeometry();
  quad.setAttribute(`position`, new BufferAttribute(new Float32Array([-1, -1, 0, 1, -1, 0, 1, 1, 0, -1, -1, 0, 1, 1, 0, -1, 1, 0]), 3));

  const light = new Vector3(-0.55, 0.62, 0.56).normalize();

  const makeMesh = (kind: number, renderOrder: number, extra: ShaderMaterial[`uniforms`]) => {
    const mesh = new Mesh(quad, worldMaterial(quality, {
      uCenter: {value: new Vector2()},
      uViewport: {value: viewport},
      uRadius: {value: 1},
      uExtent: {value: PARCEL_EXTENT},
      uKind: {value: kind},
      uRotation: {value: new Matrix3()},
      uLight: {value: light},
      uBase: {value: new Vector3(1, 1, 1)},
      uLand: {value: new Vector3(1, 1, 1)},
      uAccent: {value: new Vector3(1, 1, 1)},
      uRelief: {value: 0},
      uCoat: {value: 0},
      uFluff: {value: 0},
      uSeed: {value: Math.random()},
      uCatUp: {value: new Vector3(0, 1, 0)},
      uCatForward: {value: new Vector3(0, 0, 1)},
      uCatSize: {value: 0.4},
      uCatHop: {value: 0},
      uCatLean: {value: 0},
      uParcel: {value: 0},
      uTime: time,
      uTheme: theme,
      uOpacity: {value: 0},
      uPixel: {value: 0.01},
      ...extra,
    }));

    mesh.frustumCulled = false;
    mesh.renderOrder = renderOrder;

    return mesh;
  };

  /* Worlds */

  const worlds: Array<World> = WORLDS.map((definition, index) => {
    const up = new Vector3(...definition.catUp).normalize();

    const mesh = makeMesh(definition.kind, 10 + index, {
      uExtent: {value: worldExtent(definition)},
      uBase: {value: new Vector3(...definition.base)},
      uLand: {value: new Vector3(...definition.land)},
      uAccent: {value: new Vector3(...definition.accent)},
      uRelief: {value: definition.relief},
      uCoat: {value: definition.coat},
      uFluff: {value: definition.longHaired ? 1 : 0},
      uCatUp: {value: up},
      uCatSize: {value: definition.catSize},
    });

    object.add(mesh);

    return {
      definition,
      mesh,
      center: new Vector2(),
      radius: 1,
      rotation: mesh.material.uniforms.uRotation!.value,
      up,
      launchPoint: new Vector2(),
      landingPoint: new Vector2(),
      phase: Math.random() * Math.PI * 2,
      hopStart: -10,
      parcelStart: -10,
      lookTarget: 0,
      look: 0,
      lastPoke: -10,
    };
  });

  /* Parcels in flight, and the thread they leave behind */

  const flights: Array<Flight> = [];

  for (let index = 0; index < MAX_FLIGHTS; index++) {
    const mesh = makeMesh(9, 30 + index, {});
    mesh.visible = false;

    const positions = new BufferAttribute(new Float32Array(TRAIL_POINTS * 3), 3);
    positions.setUsage(DynamicDrawUsage);

    const trailGeometry = new BufferGeometry();
    trailGeometry.setAttribute(`position`, positions);

    const trail = new Line(trailGeometry, new ShaderMaterial({
      vertexShader: TRAIL_VERTEX,
      fragmentShader: TRAIL_FRAGMENT,
      uniforms: {
        uViewport: {value: viewport},
        uHead: {value: 0},
        uOpacity: {value: 0},
        uTheme: theme,
      },
      transparent: true,
      depthTest: false,
      depthWrite: false,
      blending: CustomBlending,
      blendSrc: OneFactor,
      blendDst: OneMinusSrcAlphaFactor,
      blendSrcAlpha: OneFactor,
      blendDstAlpha: OneMinusSrcAlphaFactor,
    }));

    // Trails run behind the planets, parcels in front of them
    trail.frustumCulled = false;
    trail.renderOrder = 5;
    trail.visible = false;

    object.add(mesh, trail);

    flights.push({
      mesh,
      trail,
      positions,
      center: mesh.material.uniforms.uCenter!.value,
      rotation: mesh.material.uniforms.uRotation!.value,
      axis: new Vector3(1, 1, 0).normalize(),
      active: false,
      from: 0,
      to: 0,
      age: 0,
      duration: 1,
      landed: -1,
    });
  }

  function launch(from: number, to: number, now: number, progress = 0) {
    const flight = flights.find(candidate => !candidate.active);
    const sender = worlds[from];
    const receiver = worlds[to];

    if (!flight || !sender || !receiver || from === to)
      return;

    flight.active = true;
    flight.from = from;
    flight.to = to;
    flight.duration = 2.3 + Math.random() * 0.8;
    flight.age = progress * flight.duration;
    flight.landed = -1;
    flight.axis.set(Math.random() - 0.5, Math.random() - 0.5, Math.random() - 0.5).normalize();

    // Both kittens turn toward each other, and the sender jumps as it throws
    sender.hopStart = now;
    sender.lookTarget = Math.sign(receiver.center.x - sender.center.x);
    receiver.lookTarget = Math.sign(sender.center.x - receiver.center.x);
  }

  function pickAndLaunch(now: number, from?: number) {
    const busy = new Set(flights.filter(flight => flight.active).flatMap(flight => [flight.from, flight.to]));
    const free = worlds.map((_, index) => index).filter(index => !busy.has(index));

    const sender = from ?? free[Math.floor(Math.random() * free.length)];
    if (sender === undefined)
      return;

    const receivers = worlds.map((_, index) => index).filter(index => index !== sender && (!busy.has(index) || free.length < 2));
    const receiver = receivers[Math.floor(Math.random() * receivers.length)];

    if (receiver !== undefined) {
      launch(sender, receiver, now);
    }
  }

  /* Frame update */

  const euler = new Euler();
  const quaternion = new Quaternion();
  const matrix = new Matrix4();
  const forward = new Vector3();
  const scratch = new Vector3();
  const control = new Vector2();

  let age = 0;
  let nextLaunch = 1.6;
  let seeded = false;

  function updateWorld(world: World, index: number, elapsed: number, stage: Stage, drift: Vector2) {
    const {definition, mesh} = world;
    const uniforms = mesh.material.uniforms;

    const [x, y, radius] = stage.size < 360 ? definition.compact : definition.wide;

    // Worlds pop in one after the other
    const appear = animated ? clamp01((age - 0.15 - index * 0.22) / 0.9) : 1;
    const scale = appear > 0 ? 0.55 + 0.45 * easeOutBack(appear) : 0;

    const bob = Math.sin(elapsed * 0.55 + world.phase) * 0.012 * stage.size;

    world.radius = radius * stage.size * scale;
    world.center.set(
      stage.left + x * stage.size - drift.x * definition.depth * 9,
      stage.top + y * stage.size + bob + drift.y * definition.depth * 7,
    );

    // Planets rock on themselves rather than spin, so that their kitten
    // stays where we can see it
    euler.set(
      Math.sin(elapsed * 0.43 + world.phase) * 0.07,
      Math.sin(elapsed * 0.31 + world.phase * 2.0) * 0.20,
      Math.sin(elapsed * 0.37 + world.phase * 3.0) * 0.05,
    );

    world.rotation.setFromMatrix4(matrix.makeRotationFromQuaternion(quaternion.setFromEuler(euler)));

    // The kitten faces us, turned toward whoever it last traded with
    world.look += (world.lookTarget - world.look) * 0.06;

    forward.set(Math.sin(world.look * 0.6), 0, Math.cos(world.look * 0.6));
    forward.addScaledVector(world.up, -forward.dot(world.up)).normalize();

    const hop = clamp01((elapsed - world.hopStart) / HOP_DURATION);
    const hopHeight = hop < 1 ? Math.sin(hop * Math.PI) * 0.14 : 0;

    // A parcel that just landed sits next to the kitten for a moment
    const rest = elapsed - world.parcelStart;
    const parcel = rest < 0 || rest > PARCEL_REST
      ? 0
      : Math.min(easeOutBack(clamp01(rest / 0.3)), clamp01((PARCEL_REST - rest) / 0.35));

    // Both spots are expressed the way the shader places the kitten: from
    // where it sits, along its own up, right and forward directions
    const project = (target: Vector2, right: number, up: number, ahead: number) => {
      scratch.crossVectors(world.up, forward).multiplyScalar(right * definition.catSize);
      scratch.addScaledVector(world.up, 0.975 + up * definition.catSize);
      scratch.addScaledVector(forward, ahead * definition.catSize);
      scratch.applyMatrix3(world.rotation);

      target.set(world.center.x + scratch.x * world.radius, world.center.y - scratch.y * world.radius);
    };

    project(world.launchPoint, 0, 1.75, 0.1);
    project(world.landingPoint, -0.74, 0.23, 0.28);

    uniforms.uCenter!.value.copy(world.center);
    uniforms.uRadius!.value = Math.max(world.radius, 0.001);
    uniforms.uPixel!.value = 1 / Math.max(world.radius * pixelRatio.value, 1);
    uniforms.uOpacity!.value = clamp01(appear * 2.5);
    uniforms.uCatForward!.value.copy(forward);
    uniforms.uCatHop!.value = hopHeight;
    uniforms.uCatLean!.value = world.look * -0.16;
    uniforms.uParcel!.value = parcel;

    mesh.visible = appear > 0;
  }

  function updateFlight(flight: Flight, dt: number, elapsed: number, stage: Stage) {
    const sender = worlds[flight.from];
    const receiver = worlds[flight.to];

    if (!flight.active || !sender || !receiver) {
      flight.mesh.visible = false;
      flight.trail.visible = false;
      return;
    }

    flight.age += dt;

    const progress = clamp01(flight.age / flight.duration);
    const eased = easeInOutSine(progress);

    if (progress >= 1 && flight.landed < 0) {
      flight.landed = 0;

      receiver.hopStart = elapsed;
      receiver.parcelStart = elapsed;
    }

    if (flight.landed >= 0)
      flight.landed += dt;

    // Parcels are lobbed: the trajectory bulges upward, more so over
    // longer distances
    const start = sender.launchPoint;
    const end = receiver.landingPoint;
    const lift = 0.09 * stage.size + 0.16 * start.distanceTo(end);

    control.set((start.x + end.x) / 2, Math.min(start.y, end.y) - lift);

    const along = (t: number, target: Vector2) => {
      const u = 1 - t;

      return target.set(
        u * u * start.x + 2 * u * t * control.x + t * t * end.x,
        u * u * start.y + 2 * u * t * control.y + t * t * end.y,
      );
    };

    const positions = flight.positions.array as Float32Array;

    for (let point = 0; point < TRAIL_POINTS; point++) {
      const t = point / (TRAIL_POINTS - 1);
      along(t, flight.center);

      positions[point * 3] = flight.center.x;
      positions[point * 3 + 1] = flight.center.y;
      positions[point * 3 + 2] = t;
    }

    flight.positions.needsUpdate = true;

    along(eased, flight.center);

    const size = 0.034 * stage.size;
    const grow = easeOutBack(clamp01(flight.age / 0.3));
    const shrink = clamp01((1 - progress) / 0.06);

    const uniforms = flight.mesh.material.uniforms;
    uniforms.uRadius!.value = Math.max(size * grow * (0.4 + 0.6 * shrink), 0.001);
    uniforms.uPixel!.value = 1 / Math.max(uniforms.uRadius!.value * pixelRatio.value, 1);
    uniforms.uOpacity!.value = shrink;

    flight.rotation.setFromMatrix4(matrix.makeRotationFromQuaternion(quaternion.setFromAxisAngle(flight.axis, flight.age * 2.4 + flight.from)));

    const trailUniforms = flight.trail.material.uniforms;
    trailUniforms.uHead!.value = eased;
    trailUniforms.uOpacity!.value = flight.landed < 0 ? clamp01(flight.age / 0.3) : clamp01(1 - flight.landed / 0.8);

    flight.mesh.visible = flight.landed < 0;
    flight.trail.visible = true;

    if (flight.landed > 0.8) {
      flight.active = false;
    }
  }

  function update(dt: number, elapsed: number, stage: Stage, pointer: Vector2 | null, drift: Vector2) {
    age += dt;

    worlds.forEach((world, index) => {
      updateWorld(world, index, elapsed, stage, drift);
    });

    // Without animation the scene is a snapshot: it's set up as if we had
    // caught the kittens in the middle of an exchange
    if (!animated) {
      if (!seeded) {
        seeded = true;

        launch(2, 0, elapsed, 0.55);
        launch(1, 3, elapsed, 0.40);
      }
    } else {
      if (age > nextLaunch) {
        nextLaunch = age + 1.5 + Math.random() * 1.8;
        pickAndLaunch(elapsed);
      }

      // Poking a planet makes its kitten send something right away
      if (pointer) {
        worlds.forEach((world, index) => {
          if (pointer.distanceTo(world.center) < world.radius * 1.3 && elapsed - world.lastPoke > 1.4) {
            world.lastPoke = elapsed;
            pickAndLaunch(elapsed, index);
          }
        });
      }
    }

    for (const flight of flights) {
      updateFlight(flight, dt, elapsed, stage);
    }
  }

  function dispose() {
    quad.dispose();

    for (const world of worlds)
      world.mesh.material.dispose();

    for (const flight of flights) {
      flight.mesh.material.dispose();
      flight.trail.geometry.dispose();
      flight.trail.material.dispose();
    }
  }

  return {object, update, dispose};
}

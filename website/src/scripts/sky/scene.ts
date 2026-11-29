import {CONSTELLATION_LIBRARY} from '../../data/constellations';

import type {SkyQuality}       from './quality';

import {
  BufferAttribute,
  BufferGeometry,
  Camera,
  CustomBlending,
  DoubleSide,
  DynamicDrawUsage,
  Group,
  LinearFilter,
  LinearMipmapLinearFilter,
  LineSegments,
  Matrix3,
  Matrix4,
  Mesh,
  OneFactor,
  OneMinusSrcAlphaFactor,
  PerspectiveCamera,
  Points,
  Quaternion,
  Scene,
  ShaderMaterial,
  Texture,
  TextureLoader,
  Vector2,
  Vector3,
  Vector4,
  ZeroFactor,
  WebGLRenderTarget,
  WebGLRenderer,
} from 'three';

import {
  CAT_FRAGMENT,
  CAT_VERTEX,
  FULLSCREEN_VERTEX,
  LINES_FRAGMENT,
  LINES_VERTEX,
  METEOR_FRAGMENT,
  METEOR_VERTEX,
  MOON_ERASE_FRAGMENT,
  MOON_FRAGMENT,
  MOON_VERTEX,
  NEBULA_COMPOSITE_FRAGMENT,
  NEBULA_FRAGMENT,
  STARS_FRAGMENT,
  STARS_VERTEX,
} from './shaders';

export interface SkySceneOptions {
  canvas: HTMLCanvasElement;
  context: WebGL2RenderingContext;
  quality: SkyQuality;
  theme: string;

  // Element the moon is drawn over; the scene follows it around the page
  moonAnchor: HTMLElement | null;

  // Picture whose outline is cut out of the sky
  catImage: HTMLImageElement | null;

  // Called the first time the moon is drawn
  onMoonRise: () => void;

  // Called when even the lowest settings can't hold a decent frame rate
  onStruggle: () => void;
}

export interface SkyScene {
  setTheme: (theme: string, immediate: boolean) => void;
  dispose: () => void;
}

const TAU = Math.PI * 2;

const FIELD_OF_VIEW = 62;
const SKY_SPEED = 0.021;
const SKY_AXIS = new Vector3(0.25, 0.92, 0.30).normalize();
const GALACTIC_POLE = new Vector3(0.42, 0.38, 0.82).normalize();

// How far the stars travel when the page scrolls, relative to the content
const SCROLL_PARALLAX = 0.11;

const MOON_HALO_EXTENT = 2.0;

// Where the Sun is, as seen from the page: up and to the left, far enough
// behind us to leave the moon a few days short of full
const MOON_LIGHT = new Vector3(-0.50, 0.40, 0.77).normalize();

// How much the terrain slopes are exaggerated, so that relief still reads
// on a moon a few hundred pixels wide
const MOON_BUMP = 3.2;

// The moon leans to one side, as it does when it's low above the horizon
const MOON_LEAN = -0.30;

// Frame time above which the scene starts shedding work
const SLOW_FRAME_MS = 26;
const FRAMES_PER_SAMPLE = 60;

function easeOutCubic(t: number) {
  return 1 - Math.pow(1 - t, 3);
}

function clamp01(t: number) {
  return Math.min(1, Math.max(0, t));
}

function randomDirection(target: Vector3) {
  const theta = TAU * Math.random();
  const y = 2 * Math.random() - 1;
  const r = Math.sqrt(1 - y * y);

  return target.set(r * Math.cos(theta), y, r * Math.sin(theta));
}

function gaussian() {
  return (Math.random() + Math.random() + Math.random() + Math.random() - 2) / 2;
}

// Shared by every material of the scene: nothing here is a solid object, and
// what's laid out in CSS pixels (where the vertical axis points down) ends
// up wound the other way around, so both faces have to be drawn
function flat(material: ShaderMaterial) {
  material.side = DoubleSide;
  material.transparent = true;
  material.depthTest = false;
  material.depthWrite = false;

  return material;
}

function premultiplied(material: ShaderMaterial) {
  flat(material);
  material.blending = CustomBlending;
  material.blendSrc = OneFactor;
  material.blendDst = OneMinusSrcAlphaFactor;
  material.blendSrcAlpha = OneFactor;
  material.blendDstAlpha = OneMinusSrcAlphaFactor;

  return material;
}

// Removes what's underneath instead of painting over it, in proportion to
// the alpha of the fragment
function erasing(material: ShaderMaterial) {
  flat(material);
  material.blending = CustomBlending;
  material.blendSrc = ZeroFactor;
  material.blendDst = OneMinusSrcAlphaFactor;
  material.blendSrcAlpha = ZeroFactor;
  material.blendDstAlpha = OneMinusSrcAlphaFactor;

  return material;
}

function fullscreenTriangle() {
  const geometry = new BufferGeometry();
  geometry.setAttribute(`position`, new BufferAttribute(new Float32Array([-1, -1, 0, 3, -1, 0, -1, 3, 0]), 3));

  return geometry;
}

/* ───────────────────────────── Stars ───────────────────────────── */

interface ConstellationState {
  center: Vector3;
  radius: number;

  // Range of vertices holding this constellation's edges
  start: number;
  count: number;

  active: boolean;
  draw: number;
  glow: number;
  heldUntil: number;
}

interface Heavens {
  starGeometry: BufferGeometry;
  lineGeometry: BufferGeometry;
  lineAnimation: BufferAttribute;
  constellations: Array<ConstellationState>;
}

function buildHeavens(starCount: number): Heavens {
  const positions: Array<number> = [];
  const stars: Array<number> = [];
  const brightness: Array<number> = [];

  const direction = new Vector3();
  const tangent = new Vector3();

  const pushStar = (dir: Vector3, radius: number, alpha: number, speed: number) => {
    positions.push(dir.x, dir.y, dir.z);
    stars.push(radius, Math.random(), speed, Math.random());
    brightness.push(alpha);
  };

  for (let i = 0; i < starCount; i++) {
    const roll = Math.random();

    if (roll < 0.34) {
      // Faint dust gathered around the galactic plane
      randomDirection(tangent).cross(GALACTIC_POLE).normalize();
      direction.copy(tangent).addScaledVector(GALACTIC_POLE, gaussian() * 0.36).normalize();

      pushStar(direction, 0.22 + Math.pow(Math.random(), 3) * 0.75, 0.25 + Math.random() * 0.45, 0.3 + Math.random() * 0.8);
    } else if (roll < 0.355) {
      // A handful of first-magnitude stars
      pushStar(randomDirection(direction), 1.45 + Math.random() * 0.8, 0.85 + Math.random() * 0.15, 0.5 + Math.random() * 0.6);
    } else {
      pushStar(randomDirection(direction), 0.25 + Math.pow(Math.random(), 2.2) * 1.15, 0.3 + Math.random() * 0.6, 0.3 + Math.random() * 0.8);
    }
  }

  // Constellations are spread so that no two of them overlap
  const anchors: Array<Vector3> = [];
  const minCos = Math.cos(0.42);

  for (let attempts = 0; anchors.length < 40 && attempts < 4000; attempts++) {
    const candidate = randomDirection(new Vector3());
    if (anchors.every(anchor => anchor.dot(candidate) < minCos)) {
      anchors.push(candidate);
    }
  }

  const patterns = CONSTELLATION_LIBRARY.slice().sort(() => Math.random() - 0.5);

  const linePositions: Array<number> = [];
  const lineEdges: Array<number> = [];
  const constellations: Array<ConstellationState> = [];

  const ex = new Vector3();
  const ey = new Vector3();
  const up = new Vector3();

  anchors.forEach((anchor, index) => {
    const pattern = patterns[index];
    if (!pattern)
      return;

    // Orthonormal basis of the plane tangent to the sphere at the anchor
    up.set(0, 1, 0);
    if (Math.abs(anchor.y) > 0.95)
      up.set(1, 0, 0);

    ex.crossVectors(up, anchor).normalize();
    ey.crossVectors(anchor, ex).normalize();

    const size = 0.11 + Math.random() * 0.07;
    const rotation = Math.random() * TAU;
    const cos = Math.cos(rotation);
    const sin = Math.sin(rotation);

    const nodes = pattern.stars.map(([nx, ny]) => {
      const lx = (nx - 0.5) * 2 * size + (Math.random() - 0.5) * 0.008;
      const ly = (ny - 0.5) * 2 * size + (Math.random() - 0.5) * 0.008;

      const node = new Vector3()
        .copy(anchor)
        .addScaledVector(ex, lx * cos - ly * sin)
        .addScaledVector(ey, lx * sin + ly * cos)
        .normalize();

      pushStar(node, 1.4 + Math.random() * 0.6, 0.9 + Math.random() * 0.1, 0.6 + Math.random() * 0.5);

      return node;
    });

    const start = linePositions.length / 3;

    pattern.edges.forEach(([a, b], edgeIndex) => {
      const from = nodes[a];
      const to = nodes[b];
      if (!from || !to)
        return;

      linePositions.push(from.x, from.y, from.z, to.x, to.y, to.z);
      lineEdges.push(0, edgeIndex, pattern.edges.length, 1, edgeIndex, pattern.edges.length);
    });

    constellations.push({
      center: anchor,
      radius: size * 1.25,
      start,
      count: linePositions.length / 3 - start,
      active: false,
      draw: 0,
      glow: 0,
      heldUntil: 0,
    });
  });

  const starGeometry = new BufferGeometry();
  starGeometry.setAttribute(`position`, new BufferAttribute(new Float32Array(positions), 3));
  starGeometry.setAttribute(`aStar`, new BufferAttribute(new Float32Array(stars), 4));
  starGeometry.setAttribute(`aBright`, new BufferAttribute(new Float32Array(brightness), 1));

  const lineAnimation = new BufferAttribute(new Float32Array(linePositions.length / 3 * 2), 2);
  lineAnimation.setUsage(DynamicDrawUsage);

  const lineGeometry = new BufferGeometry();
  lineGeometry.setAttribute(`position`, new BufferAttribute(new Float32Array(linePositions), 3));
  lineGeometry.setAttribute(`aEdge`, new BufferAttribute(new Float32Array(lineEdges), 3));
  lineGeometry.setAttribute(`aAnim`, lineAnimation);

  return {starGeometry, lineGeometry, lineAnimation, constellations};
}

/* ───────────────────────────── Scene ───────────────────────────── */

interface Meteor {
  mesh: Mesh<BufferGeometry, ShaderMaterial>;
  head: Vector2;
  velocity: Vector2;
  life: number;
  duration: number;
}

export function createSkyScene({canvas, context, quality, theme, moonAnchor, catImage, onMoonRise, onStruggle}: SkySceneOptions): SkyScene {
  const animated = quality.tier !== `static`;

  const renderer = new WebGLRenderer({canvas, context, alpha: true, antialias: false, depth: false, stencil: false});
  renderer.setClearColor(0x000000, 0);
  renderer.autoClear = false;

  const camera = new PerspectiveCamera(FIELD_OF_VIEW, 1, 0.1, 10);
  const flatCamera = new Camera();

  // Declared upfront: pictures that are already loaded report back before
  // the rest of the scene is set up
  let disposed = false;
  let renderRequested = false;

  const viewport = new Vector2(1, 1);
  const pixelRatio = {value: 0};
  const time = {value: 0};
  const themeMix = {value: theme === `light` ? 1 : 0};
  const intro = {value: animated ? 0 : 1};

  /* Sky: stars and constellations share a group that slowly turns */

  const {starGeometry, lineGeometry, lineAnimation, constellations} = buildHeavens(quality.starCount);

  const pointer = new Vector2(0, 0);
  const pointerTarget = new Vector2(0, 0);
  const pointerOn = {value: 0};
  let pointerInside = false;

  const starMaterial = premultiplied(new ShaderMaterial({
    vertexShader: STARS_VERTEX,
    fragmentShader: STARS_FRAGMENT,
    uniforms: {
      uTime: time,
      uPixelRatio: pixelRatio,
      uIntro: intro,
      uTheme: themeMix,
      uOpacity: {value: 0.56},
      uPointerOn: pointerOn,
      uPointer: {value: pointer},
      uViewport: {value: viewport},
    },
  }));

  const lineMaterial = premultiplied(new ShaderMaterial({
    vertexShader: LINES_VERTEX,
    fragmentShader: LINES_FRAGMENT,
    uniforms: {
      uIntro: intro,
      uTheme: themeMix,
      uOpacity: {value: 1},
    },
  }));

  const stars = new Points(starGeometry, starMaterial);
  stars.frustumCulled = false;

  const lines = new LineSegments(lineGeometry, lineMaterial);
  lines.frustumCulled = false;

  const sky = new Group();
  sky.add(lines, stars);

  const skyScene = new Scene();
  skyScene.add(sky);

  /* Nebula: shaded at low resolution, then stretched over the canvas */

  const nebulaTarget = new WebGLRenderTarget(quality.nebulaWidth, quality.nebulaWidth, {
    minFilter: LinearFilter,
    magFilter: LinearFilter,
    depthBuffer: false,
    stencilBuffer: false,
  });

  const cameraMatrix = new Matrix3();
  const skyInverseMatrix = new Matrix3();
  const tangent = new Vector2(1, 1);

  const nebulaMaterial = new ShaderMaterial({
    vertexShader: FULLSCREEN_VERTEX,
    fragmentShader: NEBULA_FRAGMENT,
    depthTest: false,
    depthWrite: false,
    uniforms: {
      uCamera: {value: cameraMatrix},
      uSkyInverse: {value: skyInverseMatrix},
      uTan: {value: tangent},
      uBand: {value: GALACTIC_POLE},
      uTime: time,
      uTheme: themeMix,
      uIntro: intro,
    },
  });

  const nebulaCompositeMaterial = premultiplied(new ShaderMaterial({
    vertexShader: FULLSCREEN_VERTEX,
    fragmentShader: NEBULA_COMPOSITE_FRAGMENT,
    uniforms: {
      uNebula: {value: nebulaTarget.texture},
      uResolution: {value: new Vector2(1, 1)},
    },
  }));

  const triangle = fullscreenTriangle();

  const nebulaPass = new Mesh(triangle, nebulaMaterial);
  nebulaPass.frustumCulled = false;

  const nebulaComposite = new Mesh(triangle, nebulaCompositeMaterial);
  nebulaComposite.frustumCulled = false;

  const nebulaScene = new Scene();
  nebulaScene.add(nebulaPass);

  const nebulaCompositeScene = new Scene();
  nebulaCompositeScene.add(nebulaComposite);

  /* Overlay: everything positioned in CSS pixels (meteors and the moon) */

  const overlayScene = new Scene();

  const meteorGeometry = new BufferGeometry();
  meteorGeometry.setAttribute(`position`, new BufferAttribute(new Float32Array([0, -1, 0, 1, -1, 0, 1, 1, 0, 0, -1, 0, 1, 1, 0, 0, 1, 0]), 3));

  const meteors: Array<Meteor> = [];
  for (let i = 0; i < 2; i++) {
    const head = new Vector2();
    const velocity = new Vector2(1, 0);

    const material = premultiplied(new ShaderMaterial({
      vertexShader: METEOR_VERTEX,
      fragmentShader: METEOR_FRAGMENT,
      uniforms: {
        uHead: {value: head},
        uDirection: {value: new Vector2(1, 0)},
        uViewport: {value: viewport},
        uLength: {value: 160},
        uWidth: {value: 2.2},
        uAlpha: {value: 0},
      },
    }));

    const mesh = new Mesh(meteorGeometry, material);
    mesh.frustumCulled = false;
    mesh.visible = false;
    mesh.renderOrder = 0;

    overlayScene.add(mesh);
    meteors.push({mesh, head, velocity, life: 0, duration: 1});
  }

  const moonCenter = new Vector2();
  const moonRadius = {value: 1};
  const moonOpacity = {value: 0};
  const moonRotationMatrix = new Matrix3();

  const quadGeometry = new BufferGeometry();
  quadGeometry.setAttribute(`position`, new BufferAttribute(new Float32Array([-1, -1, 0, 1, -1, 0, 1, 1, 0, -1, -1, 0, 1, 1, 0, -1, 1, 0]), 3));

  // The moon only shows up once both of its maps have arrived
  const textureLoader = new TextureLoader();
  let moonMapsPending = 2;

  const loadMoonMap = (path: string, mipmaps: boolean) => {
    const texture = textureLoader.load(path, () => {
      moonMapsPending -= 1;
      requestRender();
    });

    texture.generateMipmaps = mipmaps;
    texture.minFilter = mipmaps ? LinearMipmapLinearFilter : LinearFilter;
    texture.magFilter = LinearFilter;
    texture.anisotropy = Math.min(4, renderer.capabilities.getMaxAnisotropy());

    return texture;
  };

  // Both maps come from NASA's CGI Moon Kit (svs.gsfc.nasa.gov/4720, public
  // domain), cropped to the 210 degrees of longitude centered on the near
  // side: the albedo from the LROC WAC color mosaic, and the relief from
  // the LOLA elevation model, stored as the eastward and northward slopes
  // of the terrain (0.5 being flat ground, and 1.3 the scale applied).
  //
  // The relief holds its two maps side by side, which mipmaps would blend
  const moonAlbedo = loadMoonMap(`/moon/albedo.webp`, true);
  const moonRelief = loadMoonMap(`/moon/relief.webp`, false);

  const moonUniforms = {
    uCenter: {value: moonCenter},
    uViewport: {value: viewport},
    uRadius: moonRadius,
    uOpacity: moonOpacity,
  };

  const moonErase = new Mesh(quadGeometry, erasing(new ShaderMaterial({
    vertexShader: MOON_VERTEX,
    fragmentShader: MOON_ERASE_FRAGMENT,
    uniforms: {
      ...moonUniforms,
      uExtent: {value: 1.05},
    },
  })));

  const moonSurface = new Mesh(quadGeometry, premultiplied(new ShaderMaterial({
    vertexShader: MOON_VERTEX,
    fragmentShader: MOON_FRAGMENT,
    uniforms: {
      ...moonUniforms,
      uExtent: {value: MOON_HALO_EXTENT},
      uAlbedo: {value: moonAlbedo},
      uRelief: {value: moonRelief},
      uRotation: {value: moonRotationMatrix},
      uLight: {value: MOON_LIGHT},
      uTheme: themeMix,
      uBump: {value: MOON_BUMP},
    },
  })));

  const moon = new Group();
  moon.add(moonErase, moonSurface);
  moon.visible = false;

  moonErase.frustumCulled = false;
  moonErase.renderOrder = 1;

  moonSurface.frustumCulled = false;
  moonSurface.renderOrder = 2;

  overlayScene.add(moon);

  /* Cat: its outline is removed from everything drawn so far */

  const catRect = new Vector4();
  const catTexture = new Texture();

  const catGeometry = new BufferGeometry();
  catGeometry.setAttribute(`position`, new BufferAttribute(new Float32Array([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 0, 0, 1, 1, 0, 0, 1, 0]), 3));

  const cat = new Mesh(catGeometry, erasing(new ShaderMaterial({
    vertexShader: CAT_VERTEX,
    fragmentShader: CAT_FRAGMENT,
    uniforms: {
      uCat: {value: catTexture},
      uRect: {value: catRect},
      uViewport: {value: viewport},
      uOpacity: {value: 1},
    },
  })));

  cat.frustumCulled = false;
  cat.renderOrder = 3;
  cat.visible = false;

  overlayScene.add(cat);

  let catReady = false;

  function onCatLoaded() {
    if (!catImage || catImage.naturalWidth === 0)
      return;

    catTexture.image = catImage;
    catTexture.needsUpdate = true;

    catReady = true;
    requestRender();
  }

  if (catImage?.complete)
    onCatLoaded();
  else
    catImage?.addEventListener(`load`, onCatLoaded, {once: true});


  /* Layout */

  let width = 0;
  let height = 0;
  let focalLength = 1;
  let pixelRatioCap = quality.maxPixelRatio;

  function resize() {
    // The canvas is sized by CSS, which (unlike the window) doesn't change
    // when mobile browsers show or hide their toolbars
    const nextWidth = Math.max(1, canvas.clientWidth || window.innerWidth);
    const nextHeight = Math.max(1, canvas.clientHeight || window.innerHeight);
    const nextPixelRatio = Math.min(window.devicePixelRatio || 1, pixelRatioCap);

    if (nextWidth === width && nextHeight === height && nextPixelRatio === pixelRatio.value)
      return;

    width = nextWidth;
    height = nextHeight;
    pixelRatio.value = nextPixelRatio;

    renderer.setPixelRatio(pixelRatio.value);
    renderer.setSize(width, height, false);

    viewport.set(width, height);

    camera.aspect = width / height;
    camera.updateProjectionMatrix();

    const tanHalf = Math.tan(FIELD_OF_VIEW * Math.PI / 360);
    tangent.set(tanHalf * camera.aspect, tanHalf);
    focalLength = height / 2 / tanHalf;

    const nebulaHeight = Math.max(32, Math.round(quality.nebulaWidth * height / width));
    nebulaTarget.setSize(quality.nebulaWidth, nebulaHeight);
    nebulaCompositeMaterial.uniforms.uResolution!.value.set(width * pixelRatio.value, height * pixelRatio.value);

    resetSampling();
  }

  /* Moon tracking */

  let moonInView = false;
  let moonAge = 0;

  const moonTilt = new Vector2();
  const moonTiltTarget = new Vector2();
  const moonQuaternion = new Quaternion();
  const moonStepQuaternion = new Quaternion();
  const moonMatrix = new Matrix4();
  const axisX = new Vector3(1, 0, 0);
  const axisY = new Vector3(0, 1, 0);
  const axisZ = new Vector3(0, 0, 1);

  const moonObserver = moonAnchor && new IntersectionObserver(([entry]) => {
    moonInView = entry?.isIntersecting ?? false;
    requestRender();
  }, {rootMargin: `40% 40% 40% 40%`});

  if (moonAnchor)
    moonObserver?.observe(moonAnchor);

  function updateMoon(dt: number) {
    moon.visible = moonInView && moonAnchor !== null && moonMapsPending === 0;
    if (!moon.visible || !moonAnchor)
      return;

    const rect = moonAnchor.getBoundingClientRect();
    const radius = rect.width / 2;

    // The moon rises into place the first time it shows up
    if (moonAge === 0)
      onMoonRise();

    moonAge += Math.max(dt, 0.001);
    const risen = animated ? easeOutCubic(clamp01(moonAge / 2.2)) : 1;

    moonCenter.set(rect.left + rect.width / 2, rect.top + rect.height / 2 + (1 - risen) * radius * 0.10);
    moonRadius.value = radius;
    moonOpacity.value = animated ? clamp01(moonAge / 1.4) : 1;

    if (pointerInside) {
      moonTiltTarget.set(
        clamp01(Math.abs(pointerPixels.x - moonCenter.x) / width) * Math.sign(pointerPixels.x - moonCenter.x),
        clamp01(Math.abs(pointerPixels.y - moonCenter.y) / height) * Math.sign(pointerPixels.y - moonCenter.y),
      );
    } else {
      moonTiltTarget.set(0, 0);
    }

    moonTilt.lerp(moonTiltTarget, 1 - Math.exp(-dt * 3));

    // The Moon always shows the same face, but not quite from the same
    // angle: it rocks slowly (its libration), which is all the motion it
    // gets here, along with a nudge toward the pointer
    const swayEast = Math.sin(elapsed * 0.11) * 0.075 + moonTilt.x * 0.10;
    const swayNorth = Math.sin(elapsed * 0.083 + 1.3) * 0.055 + moonTilt.y * 0.08;

    moonQuaternion.setFromAxisAngle(axisZ, MOON_LEAN);
    moonQuaternion.multiply(moonStepQuaternion.setFromAxisAngle(axisX, swayNorth));
    moonQuaternion.multiply(moonStepQuaternion.setFromAxisAngle(axisY, swayEast));

    moonRotationMatrix.setFromMatrix4(moonMatrix.makeRotationFromQuaternion(moonQuaternion));
  }

  // Where the picture of the cat actually is: it's fitted inside its element
  // without being stretched, and follows whatever transform applies to it
  function updateCat() {
    cat.visible = catReady && moonInView && catImage !== null;
    if (!cat.visible || !catImage)
      return;

    const rect = catImage.getBoundingClientRect();
    const scale = Math.min(rect.width / catImage.naturalWidth, rect.height / catImage.naturalHeight);

    const drawnWidth = catImage.naturalWidth * scale;
    const drawnHeight = catImage.naturalHeight * scale;

    catRect.set(rect.left + (rect.width - drawnWidth) / 2, rect.top + (rect.height - drawnHeight) / 2, drawnWidth, drawnHeight);
  }

  /* Pointer */

  const pointerPixels = new Vector2();

  function onPointerMove(event: PointerEvent) {
    if (event.pointerType === `touch`)
      return;

    pointerInside = true;
    pointerPixels.set(event.clientX, event.clientY);
    pointerTarget.set(event.clientX / width * 2 - 1, 1 - event.clientY / height * 2);
  }

  function onPointerLeave() {
    pointerInside = false;
  }

  if (quality.pointer) {
    window.addEventListener(`pointermove`, onPointerMove, {passive: true});
    document.documentElement.addEventListener(`pointerleave`, onPointerLeave);
  }

  /* Constellations */

  const pointerRay = new Vector3();
  const forward = new Vector3();
  const skyQuaternionInverse = new Quaternion();
  let nextSpotlight = 3.5;

  function updateConstellations(dt: number, elapsed: number) {
    // Direction the pointer aims at, expressed in the frame of the sky
    if (pointerInside) {
      pointerRay.set(pointer.x * tangent.x, pointer.y * tangent.y, -1).normalize();
      pointerRay.applyQuaternion(camera.quaternion).applyQuaternion(skyQuaternionInverse);
    }

    // From time to time a constellation in view lights up on its own
    if (elapsed > nextSpotlight) {
      nextSpotlight = elapsed + 5 + Math.random() * 5;

      forward.set(0, 0, -1).applyQuaternion(camera.quaternion).applyQuaternion(skyQuaternionInverse);

      const visible = constellations.filter(constellation => constellation.center.dot(forward) > 0.86 && !constellation.active);
      const chosen = visible[Math.floor(Math.random() * visible.length)];

      if (chosen) {
        chosen.heldUntil = elapsed + 4;
      }
    }

    let dirty = false;
    const animation = lineAnimation.array as Float32Array;

    for (const constellation of constellations) {
      const hovered = pointerInside && Math.acos(Math.min(1, constellation.center.dot(pointerRay))) < constellation.radius;
      const active = hovered || elapsed < constellation.heldUntil;

      if (active && !constellation.active && constellation.glow < 0.05)
        constellation.draw = 0;

      constellation.active = active;

      const previousDraw = constellation.draw;
      const previousGlow = constellation.glow;

      if (active) {
        constellation.glow = Math.min(1, constellation.glow + dt * 4);
        constellation.draw = Math.min(1, constellation.draw + dt / 1.3);
      } else {
        constellation.glow = Math.max(0, constellation.glow - dt / 1.6);
      }

      if (constellation.draw === previousDraw && constellation.glow === previousGlow)
        continue;

      dirty = true;

      for (let vertex = constellation.start; vertex < constellation.start + constellation.count; vertex++) {
        animation[vertex * 2] = constellation.draw;
        animation[vertex * 2 + 1] = constellation.glow;
      }
    }

    if (dirty) {
      lineAnimation.needsUpdate = true;
    }
  }

  /* Meteors */

  let nextMeteor = 4 + Math.random() * 4;

  function updateMeteors(dt: number, elapsed: number) {
    if (elapsed > nextMeteor) {
      nextMeteor = elapsed + 5 + Math.random() * 7;

      const idle = meteors.find(meteor => !meteor.mesh.visible);

      // Shooting stars belong to the night
      if (idle && themeMix.value < 0.5) {
        const angle = Math.PI / 4 + (Math.random() - 0.5) * 0.5;
        const speed = 560 + Math.random() * 320;

        idle.head.set(Math.random() * width * 0.7, 30 + Math.random() * Math.min(300, height * 0.4));
        idle.velocity.set(Math.cos(angle) * speed, Math.sin(angle) * speed);
        idle.life = 0;
        idle.duration = 0.75 + Math.random() * 0.5;
        idle.mesh.visible = true;

        idle.mesh.material.uniforms.uDirection!.value.copy(idle.velocity).normalize();
        idle.mesh.material.uniforms.uLength!.value = 110 + Math.random() * 110;
      }
    }

    for (const meteor of meteors) {
      if (!meteor.mesh.visible)
        continue;

      meteor.life += dt;
      meteor.head.addScaledVector(meteor.velocity, dt);

      const progress = meteor.life / meteor.duration;
      meteor.mesh.material.uniforms.uAlpha!.value = Math.sin(clamp01(progress) * Math.PI) * 0.9;

      if (progress >= 1) {
        meteor.mesh.visible = false;
      }
    }
  }

  /* Theme */

  let themeTarget = themeMix.value;

  function setTheme(next: string, immediate: boolean) {
    themeTarget = next === `light` ? 1 : 0;

    if (immediate || !animated) {
      themeMix.value = themeTarget;
      renderFrame(0);
    }
  }

  /* Adaptive quality */

  let sampledFrames = 0;
  let sampledTime = 0;
  let warmup = 0;
  let slowSamples = 0;
  let degradation = 0;

  function resetSampling() {
    sampledFrames = 0;
    sampledTime = 0;
    warmup = 30;
  }

  function sampleFrame(elapsedMs: number) {
    if (warmup > 0) {
      warmup -= 1;
      return;
    }

    sampledFrames += 1;
    sampledTime += elapsedMs;

    if (sampledFrames < FRAMES_PER_SAMPLE)
      return;

    const average = sampledTime / sampledFrames;

    sampledFrames = 0;
    sampledTime = 0;

    // A single slow sample can be a hiccup; two in a row is a trend
    slowSamples = average > SLOW_FRAME_MS ? slowSamples + 1 : 0;
    if (slowSamples < 2)
      return;

    slowSamples = 0;
    degradation += 1;

    if (degradation === 1 && pixelRatio.value > 1.25) {
      pixelRatioCap = 1.25;
      resize();
    } else if (degradation <= 2 && pixelRatio.value > 1) {
      degradation = 2;
      pixelRatioCap = 1;
      resize();
    } else {
      onStruggle();
    }
  }

  /* Rendering */

  const skyAxisQuaternion = new Quaternion();
  const pitchQuaternion = new Quaternion();
  const yawQuaternion = new Quaternion();
  const matrix = new Matrix4();

  let elapsed = animated ? 0 : 40;
  let skyAngle = Math.random() * TAU;

  function renderFrame(dt: number) {
    elapsed += dt;
    time.value = elapsed;

    if (animated)
      intro.value = easeOutCubic(clamp01(elapsed / 2.6));

    themeMix.value += (themeTarget - themeMix.value) * (1 - Math.exp(-dt * 5));
    if (Math.abs(themeTarget - themeMix.value) < 0.002)
      themeMix.value = themeTarget;

    pointer.lerp(pointerTarget, 1 - Math.exp(-dt * 6));
    pointerOn.value += ((pointerInside ? 1 : 0) - pointerOn.value) * (1 - Math.exp(-dt * 4));

    // The sky turns around a tilted axis, like it does around the pole star
    skyAngle += SKY_SPEED * dt;
    sky.quaternion.copy(skyAxisQuaternion.setFromAxisAngle(SKY_AXIS, skyAngle));
    skyQuaternionInverse.copy(sky.quaternion).invert();

    // Looking around: the pointer nudges the camera, and scrolling tilts it
    // down so that the stars trail behind the content
    const scrollPitch = animated ? -window.scrollY * SCROLL_PARALLAX / focalLength : 0;
    const drift = quality.pointer ? 1 : 0;

    pitchQuaternion.setFromAxisAngle(axisX, scrollPitch + pointer.y * 0.022 * drift);
    yawQuaternion.setFromAxisAngle(axisY, -pointer.x * 0.03 * drift);
    camera.quaternion.copy(yawQuaternion).multiply(pitchQuaternion);
    camera.updateMatrixWorld();

    cameraMatrix.setFromMatrix4(matrix.makeRotationFromQuaternion(camera.quaternion));
    skyInverseMatrix.setFromMatrix4(matrix.makeRotationFromQuaternion(skyQuaternionInverse));

    updateConstellations(dt, elapsed);
    updateMeteors(dt, elapsed);
    updateMoon(dt);
    updateCat();

    // Past the first downgrades, the clouds are only refreshed every other frame
    if (degradation < 2 || frame % 2 === 0) {
      renderer.setRenderTarget(nebulaTarget);
      renderer.render(nebulaScene, flatCamera);
      renderer.setRenderTarget(null);
    }

    renderer.clear(true, false, false);
    renderer.render(nebulaCompositeScene, flatCamera);
    renderer.render(skyScene, camera);
    renderer.render(overlayScene, flatCamera);
  }

  let frame = 0;
  let handle = 0;
  let lastTimestamp = 0;

  let pendingTime = 0;

  function tick(timestamp: number) {
    handle = requestAnimationFrame(tick);

    const elapsedMs = lastTimestamp ? timestamp - lastTimestamp : 16;
    lastTimestamp = timestamp;

    frame += 1;
    pendingTime += Math.min(0.05, elapsedMs / 1000);

    // Once the hero is out of sight the sky is only a backdrop seen through
    // the page's sections, and half the frame rate is plenty for it
    if (!moonInView && window.scrollY > height && frame % 2 === 1)
      return;

    renderFrame(Math.min(0.1, pendingTime));
    pendingTime = 0;

    sampleFrame(elapsedMs);
  }

  // On-demand rendering, for when there's no animation loop
  function requestRender() {
    if (animated || renderRequested || disposed)
      return;

    renderRequested = true;

    requestAnimationFrame(() => {
      renderRequested = false;

      if (!disposed) {
        renderFrame(0);
      }
    });
  }

  function onScroll() {
    if (moonInView) {
      requestRender();
    }
  }

  function onResize() {
    resize();
    requestRender();
  }

  function onVisibilityChange() {
    if (!animated)
      return;

    cancelAnimationFrame(handle);
    lastTimestamp = 0;
    resetSampling();

    if (!document.hidden) {
      handle = requestAnimationFrame(tick);
    }
  }

  window.addEventListener(`resize`, onResize);
  window.addEventListener(`scroll`, onScroll, {passive: true});
  document.addEventListener(`visibilitychange`, onVisibilityChange);

  resize();

  if (animated) {
    handle = requestAnimationFrame(tick);
  } else {
    // Fonts and images may still shift the moon's anchor after the first frame
    renderFrame(0);
    window.addEventListener(`load`, requestRender, {once: true});
    document.fonts?.ready.then(requestRender);
  }

  function dispose() {
    disposed = true;

    cancelAnimationFrame(handle);

    window.removeEventListener(`resize`, onResize);
    window.removeEventListener(`scroll`, onScroll);
    window.removeEventListener(`pointermove`, onPointerMove);
    window.removeEventListener(`load`, requestRender);
    document.removeEventListener(`visibilitychange`, onVisibilityChange);
    document.documentElement.removeEventListener(`pointerleave`, onPointerLeave);

    moonObserver?.disconnect();

    catImage?.removeEventListener(`load`, onCatLoaded);

    for (const geometry of [starGeometry, lineGeometry, triangle, meteorGeometry, quadGeometry, catGeometry])
      geometry.dispose();

    for (const material of [starMaterial, lineMaterial, nebulaMaterial, nebulaCompositeMaterial, moonErase.material, moonSurface.material, cat.material, ...meteors.map(meteor => meteor.mesh.material)])
      material.dispose();

    for (const texture of [moonAlbedo, moonRelief, catTexture])
      texture.dispose();

    nebulaTarget.dispose();
    renderer.dispose();
  }

  return {setTheme, dispose};
}

// The split 3D view: the source model in the left half, the converted model in the right
// half, moved by one camera and animated by one clock.
//
// Adapted from geometry-preview.tsx in StarBreaker (https://github.com/diogotr7/StarBreaker),
// Copyright (c) 2026 Diogo Trindade, MIT licence; see THIRD_PARTY/StarBreaker-LICENSE.txt.
// Changed here: two scenes drawn side by side in one canvas, a shared camera and clock,
// animation playback, per-side counts, and a view that fills the window.

import { useEffect, useRef } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";
import { loadModel, type ModelRef } from "./commands";

export interface SideInfo {
  vertices: number;
  triangles: number;
  bones: number;
  /** The names of the animation clips the model came with. */
  clips: string[];
}

export type Side = "left" | "right";

interface Props {
  left: ModelRef | null;
  right: ModelRef | null;
  /** Which clip plays, on both sides. */
  clip: number;
  /** Quarter turns of the right side about the up axis, to face it like the left. */
  turns: number;
  onLoaded: (side: Side, info: SideInfo | null, error: string | null) => void;
}

interface Half {
  scene: THREE.Scene;
  mixer: THREE.AnimationMixer | null;
  clips: THREE.AnimationClip[];
  generation: number;
}

/** Play one clip of a side, stopping whatever played before. */
function play(half: Half, clip: number) {
  if (!half.mixer || half.clips.length === 0) return;
  half.mixer.stopAllAction();
  half.mixer.clipAction(half.clips[Math.min(clip, half.clips.length - 1)]).play();
}

interface State {
  renderer: THREE.WebGLRenderer;
  camera: THREE.PerspectiveCamera;
  controls: OrbitControls;
  halves: Record<Side, Half>;
  shown: Record<Side, boolean>;
}

function makeScene(): THREE.Scene {
  const scene = new THREE.Scene();
  scene.add(new THREE.HemisphereLight(0xb1bfd8, 0x3a3a3a, 1.5));
  const sun = new THREE.DirectionalLight(0xffffff, 1.0);
  sun.position.set(5, 10, 7);
  scene.add(sun);
  scene.add(new THREE.GridHelper(50, 50, 0x555555, 0x333333));
  return scene;
}

function clearModel(scene: THREE.Scene) {
  const model = scene.getObjectByName("model");
  if (!model) return;
  scene.remove(model);
  model.traverse((child) => {
    if (child instanceof THREE.Mesh) {
      child.geometry.dispose();
      const materials = Array.isArray(child.material) ? child.material : [child.material];
      materials.forEach((m: THREE.Material) => m.dispose());
    }
  });
}

function measure(object: THREE.Object3D, clips: string[]): SideInfo {
  const info: SideInfo = { vertices: 0, triangles: 0, bones: 0, clips };
  const skeletons = new Set<THREE.Skeleton>();
  // Material groups of one mesh share their vertices; count each set once.
  const counted = new Set<unknown>();
  object.traverse((child) => {
    if (child instanceof THREE.Mesh) {
      const geometry = child.geometry as THREE.BufferGeometry;
      const positions = geometry.getAttribute("position");
      const shared = positions && "data" in positions ? positions.data : positions?.array.buffer;
      if (positions && !counted.has(shared)) {
        counted.add(shared);
        info.vertices += positions.count;
      }
      info.triangles += (geometry.index ? geometry.index.count : (positions?.count ?? 0)) / 3;
    }
    if (child instanceof THREE.SkinnedMesh) skeletons.add(child.skeleton);
  });
  skeletons.forEach((s) => (info.bones += s.bones.length));
  return info;
}

/** Place the camera so that every loaded model is in view. */
function fitCamera(state: State) {
  const box = new THREE.Box3();
  for (const side of ["left", "right"] as const) {
    const model = state.halves[side].scene.getObjectByName("model");
    if (model) box.expandByObject(model);
  }
  if (box.isEmpty()) return;
  const center = box.getCenter(new THREE.Vector3());
  const size = Math.max(box.getSize(new THREE.Vector3()).length(), 0.001);
  const { camera, controls } = state;
  controls.target.copy(center);
  const fov = camera.fov * (Math.PI / 180);
  const distance = (size / (2 * Math.tan(fov / 2))) * 1.2;
  const direction = camera.position.clone().sub(center);
  if (direction.lengthSq() < 1e-9) direction.set(0.4, 0.3, 1);
  camera.position.copy(center.clone().add(direction.normalize().multiplyScalar(distance)));
  camera.near = size / 100;
  camera.far = size * 100;
  camera.updateProjectionMatrix();
  controls.update();
}

export function CompareView({ left, right, clip, turns, onLoaded }: Props) {
  const clipRef = useRef(clip);
  clipRef.current = clip;
  const turnsRef = useRef(turns);
  turnsRef.current = turns;
  const containerRef = useRef<HTMLDivElement>(null);
  const stateRef = useRef<State | null>(null);
  const onLoadedRef = useRef(onLoaded);
  onLoadedRef.current = onLoaded;

  // Set the renderer up once.
  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true });
    renderer.setClearColor(0x1a1a1a);
    renderer.setPixelRatio(window.devicePixelRatio);
    renderer.setSize(container.clientWidth, container.clientHeight);
    renderer.setScissorTest(true);
    container.appendChild(renderer.domElement);

    const camera = new THREE.PerspectiveCamera(50, 1, 0.01, 10000);
    camera.position.set(2, 1.5, 4);
    const controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    controls.dampingFactor = 0.1;

    const state: State = {
      renderer,
      camera,
      controls,
      halves: {
        left: { scene: makeScene(), mixer: null, clips: [], generation: 0 },
        right: { scene: makeScene(), mixer: null, clips: [], generation: 0 },
      },
      shown: { left: false, right: false },
    };
    stateRef.current = state;

    const clock = new THREE.Clock();
    let frame = 0;
    const draw = () => {
      frame = requestAnimationFrame(draw);
      const delta = clock.getDelta();
      // One clock steps both sides, so their loops stay in step.
      state.halves.left.mixer?.update(delta);
      state.halves.right.mixer?.update(delta);
      controls.update();

      const width = container.clientWidth;
      const height = container.clientHeight;
      const both = state.shown.left && state.shown.right;
      const sides: Side[] = both ? ["left", "right"] : [state.shown.right ? "right" : "left"];
      const each = width / sides.length;
      camera.aspect = each / Math.max(height, 1);
      camera.updateProjectionMatrix();
      sides.forEach((side, i) => {
        renderer.setViewport(i * each, 0, each, height);
        renderer.setScissor(i * each, 0, each, height);
        renderer.render(state.halves[side].scene, camera);
      });
    };
    draw();

    const resize = new ResizeObserver(() => renderer.setSize(container.clientWidth, container.clientHeight));
    resize.observe(container);

    return () => {
      resize.disconnect();
      cancelAnimationFrame(frame);
      controls.dispose();
      for (const side of ["left", "right"] as const) clearModel(state.halves[side].scene);
      renderer.dispose();
      container.removeChild(renderer.domElement);
      stateRef.current = null;
    };
  }, []);

  // Load a side when its path changes.
  const load = (side: Side, model: ModelRef | null) => {
    const state = stateRef.current;
    if (!state) return;
    const half = state.halves[side];
    const generation = ++half.generation;
    clearModel(half.scene);
    half.mixer = null;
    half.clips = [];
    state.shown[side] = false;
    if (!model) {
      onLoadedRef.current(side, null, null);
      return;
    }
    loadModel(model)
      .then(
        (buffer) =>
          new Promise<void>((resolve, reject) => {
            new GLTFLoader().parse(
              buffer,
              "",
              (gltf) => {
                if (generation !== half.generation) return resolve();
                gltf.scene.name = "model";
                if (side === "right") gltf.scene.rotation.y = (turnsRef.current * Math.PI) / 2;
                half.scene.add(gltf.scene);
                half.clips = gltf.animations;
                if (gltf.animations.length > 0) {
                  half.mixer = new THREE.AnimationMixer(gltf.scene);
                  play(half, clipRef.current);
                }
                state.shown[side] = true;
                fitCamera(state);
                const names = gltf.animations.map((a, i) => a.name || `Clip ${i + 1}`);
                onLoadedRef.current(side, measure(gltf.scene, names), null);
                resolve();
              },
              (error) => reject(error),
            );
          }),
      )
      .catch((error) => {
        if (generation === half.generation) onLoadedRef.current(side, null, String(error?.message ?? error));
      });
  };

  // A side loads again only when what it shows changes, not when its object is rebuilt.
  useEffect(() => load("left", left), [left?.path, left?.collection, left?.animation, left?.written]);
  useEffect(() => load("right", right), [right?.path, right?.collection, right?.animation, right?.written]);

  useEffect(() => {
    const state = stateRef.current;
    if (!state) return;
    play(state.halves.left, clip);
    play(state.halves.right, clip);
  }, [clip]);

  useEffect(() => {
    const state = stateRef.current;
    const model = state?.halves.right.scene.getObjectByName("model");
    if (!state || !model) return;
    model.rotation.y = (turns * Math.PI) / 2;
    fitCamera(state);
  }, [turns]);

  return <div ref={containerRef} className="view" />;
}

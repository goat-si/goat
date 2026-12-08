// The web adaptation's tests (moved from the deleted apps/web/src/v1/packages/client-runtime copy, devlog
// 2026-12-08-v1-packages-mirror-cleanup-phase3); GOAT 1's own cases stay in the sibling .test.ts file.
import { expect, it } from "vite-plus/test";
import { Group, Mesh, MeshBasicMaterial, PerspectiveCamera, PlaneGeometry } from "three";
import { createDisplayProjection, phoneDisplayLayout, updateDisplayUv } from "./phoneScene.ts";

it("keeps wide portrait frame geometry and UVs in their native orientation", () => {
  const layout = phoneDisplayLayout({ width: 2208, height: 1840, orientation: "portrait" }, 2208, 1840);
  expect(layout.aspect).toBeCloseTo(1.2);
  const geometry = new PlaneGeometry(1.2, 1);
  updateDisplayUv(geometry, 1.2, 1, layout);
  const uv = geometry.getAttribute("uv");
  expect(uv.getX(0)).toBeCloseTo(0);
  expect(uv.getY(0)).toBeCloseTo(1);
  expect(uv.getX(3)).toBeCloseTo(1);
  expect(uv.getY(3)).toBeCloseTo(0);
  geometry.dispose();
});

it.each(["landscape_left", "landscape_right"] as const)("maps an oriented landscape framebuffer for %s", (orientationName) => {
  const layout = phoneDisplayLayout({ width: 2752, height: 2064, orientation: orientationName }, 2752, 2064);
  expect(layout.aspect).toBeCloseTo(0.75);
  const orientation = new Group();
  orientation.rotation.z = layout.rotation;
  const geometry = new PlaneGeometry(0.75, 1);
  const screen = new Mesh(geometry, new MeshBasicMaterial());
  orientation.add(screen);
  updateDisplayUv(geometry, 0.75, 1, layout);
  const camera = new PerspectiveCamera(50, 1, 0.1, 100);
  camera.position.z = 5;
  camera.lookAt(0, 0, 0);
  const project = createDisplayProjection(screen, orientation, 0.75, 1, () => layout);
  expect(project(0, 0, camera, true)).toEqual({ x: 0, y: 0 });
  expect(project(1, 1, camera, true)).toEqual({ x: 1, y: 1 });
  geometry.dispose();
  screen.material.dispose();
});

it("projects front-facing hits, rejects misses and clamps captured drags", () => {
  const orientation = new Group();
  const screen = new Mesh(new PlaneGeometry(1, 2), new MeshBasicMaterial());
  orientation.add(screen);
  const camera = new PerspectiveCamera(50, 1, 0.1, 100);
  camera.position.z = 5;
  camera.lookAt(0, 0, 0);
  const project = createDisplayProjection(screen, orientation, 1, 2, () => phoneDisplayLayout(null, 100, 200));
  expect(project(0.5, 0.5, camera)).toEqual({ x: 0.5, y: 0.5 });
  expect(project(0, 0, camera)).toBeNull();
  expect(project(0, 0, camera, true)).toEqual({ x: 0, y: 0 });
  camera.position.z = -5;
  camera.lookAt(0, 0, 0);
  expect(project(0.5, 0.5, camera)).toBeNull();
  screen.geometry.dispose();
  screen.material.dispose();
});

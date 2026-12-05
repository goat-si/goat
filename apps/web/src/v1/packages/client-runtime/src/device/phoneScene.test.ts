import { expect, it } from "vitest";
import { Group, Mesh, MeshBasicMaterial, PerspectiveCamera, PlaneGeometry } from "three";
import { createDisplayProjection, phoneDisplayLayout } from "./phoneScene.ts";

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

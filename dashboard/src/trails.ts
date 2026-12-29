import { computeVisualPositions, type Vec3 } from "./sceneGeometry";
import { paths } from "./orbitPaths";
import type { SimulationOutput } from "./types";

export class TrajectoryTrailCache {
  reference = new Map<string, Vec3>();
  private simulation?: SimulationOutput;
  private logScale = false;
  private trails = new Map<string, [number, number, number][]>();

  get(sim: SimulationOutput, logScale: boolean): Map<string, [number, number, number][]> {
    // An orbit edit can keep the same name, node count and duration.
    if (sim !== this.simulation || logScale !== this.logScale) {
      this.simulation = sim;
      this.logScale = logScale;
      this.trails = paths(sim, logScale);
      this.reference = computeVisualPositions(sim, 0, logScale);
      // Fit the complete orbits once, independent of where satellites happen to be.
      for (const trajectory of sim.trajectories) {
        const offsets = this.trails.get(trajectory.id);
        const parent = this.reference.get(trajectory.parent ?? "");
        if (!offsets || !parent) continue;
        for (let i = 0; i < offsets.length; i += 8) {
          const v = offsets[i]!;
          this.reference.set("orbit:" + trajectory.id + ":" + i, [
            parent[0] + v[0],
            parent[1] + v[1],
            parent[2] + v[2],
          ]);
        }
      }
    }
    return this.trails;
  }

  invalidate(): void {
    this.simulation = undefined;
    this.trails.clear();
  }
}

// Modal transform editing (Blender-style) for viewer2's 3D canvas.
//
// Flow: select a part, press P (position) / R (rotate) / S (scale), then
// optionally X / Y / Z to constrain to a world axis (project coords:
// Y-up, north=+Z, west=+X). Mouse movement drives the value with a live
// preview applied directly to the node. Left-click or Enter confirms,
// Esc or right-click cancels. On confirm the caller receives the node's
// full local TRS to persist (POST /api/transform).
//
// All math is done in world space and converted to the node's parent
// frame, so nested GLB nodes behave correctly. Scale assumes the parent
// has no rotation for axis-constrained scaling (true for our exports).
import * as THREE from 'three';

const AXES = {
  x: new THREE.Vector3(1, 0, 0),
  y: new THREE.Vector3(0, 1, 0),
  z: new THREE.Vector3(0, 0, 1),
};

// G (Blender's "grab") is the primary move key; P kept as an alias.
export const MODE_NAMES = { g: 'move', p: 'move', r: 'rotate', s: 'scale' };

export class TransformModal {
  /**
   * @param {object} opts
   * @param {THREE.PerspectiveCamera} opts.camera
   * @param {HTMLCanvasElement} opts.canvas
   * @param {(status: string|null) => void} opts.onStatus  HUD text updates
   * @param {(node: THREE.Object3D) => void} opts.onCommit  persist the preview
   */
  constructor({ camera, canvas, onStatus, onCommit }) {
    this.camera = camera;
    this.canvas = canvas;
    this.onStatus = onStatus;
    this.onCommit = onCommit;
    this.active = false;
    this.node = null;
    this.mode = null;
    this.axis = null; // 'x' | 'y' | 'z' | null (free)
    this.origin = null;
    this._status();
  }

  _status(live) {
    if (!this.active) {
      this.onStatus(null);
      return;
    }
    const a = this.axis ? this.axis.toUpperCase() : 'free';
    let v = '';
    if (live && this.mode === 'p') {
      const d = this.node.position;
      v = ` Δ(${d.x.toFixed(3)}, ${d.y.toFixed(3)}, ${d.z.toFixed(3)}) m`;
    } else if (live && this.mode === 'r') {
      v = ` Δ${((this.origin.angle * 180) / Math.PI).toFixed(1)}°`;
    } else if (live && this.mode === 's') {
      const s = this.node.scale;
      v = this.axis
        ? ` ×${this.origin.scaleFactor.toFixed(2)} on ${this.axis.toUpperCase()}`
        : ` ×${s.x.toFixed(2)}`;
    }
    this.onStatus(`${MODE_NAMES[this.mode]} [${a}]${v} — click/Enter: OK · X/Y/Z axis · Esc: cancel`);
  }

  /** Begin editing `node` in mode `mode` ('g'|'p'|'r'|'s').
   * 'g' (grab) is canonicalized to 'p' — the move implementation and
   * HUD both key off 'p'. */
  start(node, mode) {
    this.cancel(true);
    this.node = node;
    this.mode = mode === 'g' ? 'p' : mode;
    this.axis = null;
    this.active = true;
    node.updateWorldMatrix(true, false);
    const world = new THREE.Matrix4();
    node.getWorldPosition(_v1);
    node.getWorldQuaternion(_q1);
    // Pivot: rotate/scale act around the object's visual centroid
    // (world-space bounding-box centre), not the transform origin —
    // GLB nodes often have an offset origin, which would otherwise
    // swing/drift the object across the scene.
    node.updateWorldMatrix(false, true);
    const box = new THREE.Box3().setFromObject(node);
    const centroid = box.isEmpty() ? _v1.clone() : box.getCenter(new THREE.Vector3());
    this.origin = {
      pos: node.position.clone(),
      quat: node.quaternion.clone(),
      scale: node.scale.clone(),
      worldPos: _v1.clone(),
      worldQuat: _q1.clone(),
      mouse: this._mouse(),
      angle: 0, // radians accumulated (r mode)
      scaleFactor: 1, // s mode
      centroid,
      parentInvQuat: node.parent
        ? node.parent.getWorldQuaternion(_q2).invert().clone()
        : new THREE.Quaternion(),
      parentInv: node.parent
        ? new THREE.Matrix4().copy(node.parent.matrixWorld).invert()
        : new THREE.Matrix4(),
    };
    this._status();
  }

  setAxis(axis) {
    if (!this.active) return;
    this.axis = this.axis === axis ? null : axis; // same key toggles free
    this._status(true);
  }



  _mouse() {
    const r = this.canvas.getBoundingClientRect();
    return { x: lastMouse.x - r.left, y: lastMouse.y - r.top };
  }

  /** Screen-space position (px) of a world point, origin top-left. */
  _project(worldPoint, out) {
    _v1.copy(worldPoint).project(this.camera);
    const r = this.canvas.getBoundingClientRect();
    out.x = (_v1.x * 0.5 + 0.5) * r.width;
    out.y = (-_v1.y * 0.5 + 0.5) * r.height;
    return out;
  }

  /** Screen direction (px per world unit) of the constraint axis. */
  _axisScreen(node, axisWorld) {
    const w = this.origin.worldPos;
    this._project(w, _p0);
    this._project(_v2.copy(w).addScaledVector(axisWorld, 1), _p1);
    const dx = _p1.x - _p0.x;
    const dy = _p1.y - _p0.y;
    const len = Math.hypot(dx, dy);
    return len > 1e-6 ? { dx: dx / len, dy: dy / len, len } : null; // unit dir + px-per-unit
  }

  /** Apply the live preview for a mouse move. Called from Scene3D. */
  preview() {
    if (!this.active || !this.node) return;
    const m = this._mouse();
    const s = this.origin;
    const dx = m.x - s.mouse.x;
    const dy = m.y - s.mouse.y;
    const wpp = this._worldPerPixel();
    const parentInvQuat = s.parentInvQuat;

    if (this.mode === 'p') {
      const move = _v2.set(0, 0, 0);
      if (this.axis) {
        const dir = this._axisScreen(this.node, AXES[this.axis]);
        if (dir) {
          // world units along the axis: mouse projection / px-per-unit
          const amt = (dx * dir.dx + dy * dir.dy) / dir.len;
          move.copy(AXES[this.axis]).multiplyScalar(amt);
        }
      } else {
        // free: move parallel to the view plane
        const right = _v3.setFromMatrixColumn(this.camera.matrixWorld, 0);
        const up = _v4.setFromMatrixColumn(this.camera.matrixWorld, 1);
        move.addScaledVector(right, dx * wpp).addScaledVector(up, -dy * wpp);
      }
      move.applyQuaternion(parentInvQuat); // world -> parent frame
      this.node.position.copy(s.pos).add(move);
    } else if (this.mode === 'r') {
      // angle of the mouse around the object centroid's screen position,
      // CCW in screen space (screen y is down, so negate atan2's y-down angle)
      const center = this._project(s.centroid, _p2);
      const a0 = Math.atan2(-(s.mouse.y - center.y), s.mouse.x - center.x);
      const a1 = Math.atan2(-(m.y - center.y), m.x - center.x);
      let delta = a1 - a0;
      while (delta > Math.PI) delta -= 2 * Math.PI;
      while (delta < -Math.PI) delta += 2 * Math.PI;
      s.angle = delta;
      let axisWorld;
      if (this.axis) {
        axisWorld = AXES[this.axis];
      } else {
        axisWorld = this.camera.getWorldDirection(_v5).negate(); // view axis
      }
      const rot = _q2.setFromAxisAngle(axisWorld, delta);
      // world: rot * startWorldQuat, then back to the parent frame
      const world = _q3.copy(rot).multiply(s.worldQuat);
      this.node.quaternion.copy(parentInvQuat).multiply(world);
      // keep the centroid fixed: worldPos' = C - rot·(C - worldPos₀)
      _v3.copy(s.centroid).sub(s.worldPos);
      _v3.applyQuaternion(rot).negate().add(s.centroid);
      this.node.position.copy(_v3.applyMatrix4(s.parentInv)); // world -> parent
    } else if (this.mode === 's') {
      const center = this._project(s.centroid, _p2);
      let fx = 1, fy = 1, fz = 1; // per-axis scale ratios for pivot compensation
      if (this.axis) {
        const dir = this._axisScreen(this.node, AXES[this.axis]);
        if (dir) {
          const proj = (p) => (p.x - center.x) * dir.dx + (p.y - center.y) * dir.dy;
          const startProj = proj(s.mouse);
          const curProj = proj(m);
          // clamp so crossing the centre doesn't flip through zero
          const eps = 8; // px dead-zone around the centre
          const sp = Math.abs(startProj) < eps ? (startProj < 0 ? -eps : eps) : startProj;
          const cp = Math.abs(curProj) < eps ? (curProj < 0 ? -eps : eps) : curProj;
          s.scaleFactor = cp / sp;
          const comp = AXES[this.axis];
          this.node.scale.copy(s.scale);
          this.node.scale.set(
            comp.x ? s.scale.x * s.scaleFactor : s.scale.x,
            comp.y ? s.scale.y * s.scaleFactor : s.scale.y,
            comp.z ? s.scale.z * s.scaleFactor : s.scale.z
          );
          fx = comp.x ? s.scaleFactor : 1;
          fy = comp.y ? s.scaleFactor : 1;
          fz = comp.z ? s.scaleFactor : 1;
        }
      } else {
        const d0 = Math.hypot(s.mouse.x - center.x, s.mouse.y - center.y);
        const d1 = Math.hypot(m.x - center.x, m.y - center.y);
        const factor = d0 > 1e-3 ? d1 / d0 : 1;
        s.scaleFactor = factor;
        this.node.scale.copy(s.scale).multiplyScalar(factor);
        fx = fy = fz = factor;
      }
      // keep the centroid fixed under the scale change:
      // worldPos' = C - R·D·R⁻¹·(C - worldPos₀), D = diag(fx,fy,fz) in the
      // node's local (rotated) axes
      _qi.copy(s.worldQuat).invert();
      _v3.copy(s.centroid).sub(s.worldPos);
      _v3.applyQuaternion(_qi);
      _v3.set(_v3.x * fx, _v3.y * fy, _v3.z * fz);
      _v3.applyQuaternion(s.worldQuat).negate().add(s.centroid);
      this.node.position.copy(_v3.applyMatrix4(s.parentInv)); // world -> parent
    }
    this.node.updateMatrixWorld(true);
    this._status(true);
  }

  _worldPerPixel() {
    this.node.getWorldPosition(_v1);
    const dist = this.camera.position.distanceTo(_v1);
    const h = this.canvas.clientHeight || 1;
    return (2 * dist * Math.tan((this.camera.fov * Math.PI) / 360)) / h;
  }

  /** Left-click / Enter: keep the preview and hand the TRS to the caller. */
  confirm() {
    if (!this.active || !this.node) return;
    const node = this.node;
    this.active = false;
    this.node = null;
    this._status();
    this.onCommit(node);
  }

  /** Esc / right-click: restore the node's starting transform. */
  cancel(silent = false) {
    if (!this.active || !this.node) return;
    this.node.position.copy(this.origin.pos);
    this.node.quaternion.copy(this.origin.quat);
    this.node.scale.copy(this.origin.scale);
    this.node.updateMatrixWorld(true);
    this.active = false;
    this.node = null;
    if (!silent) this._status();
  }
}

// scratch objects (module-level, single-threaded)
const _v1 = new THREE.Vector3();
const _qi = new THREE.Quaternion();
const _v2 = new THREE.Vector3();
const _v3 = new THREE.Vector3();
const _v4 = new THREE.Vector3();
const _v5 = new THREE.Vector3();
const _p0 = { x: 0, y: 0 };
const _p1 = { x: 0, y: 0 };
const _p2 = { x: 0, y: 0 };
const _q1 = new THREE.Quaternion();
const _q2 = new THREE.Quaternion();
const _q3 = new THREE.Quaternion();
// last raw mouse position, updated by Scene3D before modal calls
export const lastMouse = { x: 0, y: 0 };

/** True when the event target should not trigger shortcuts (inputs). */
export function isTypingTarget(e) {
  const t = e.target;
  return t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable);
}

/** Serialise a node's local TRS for POST /api/transform. */
export function transformOf(node) {
  const p = node.position;
  const q = node.quaternion;
  const s = node.scale;
  return {
    translation: [p.x, p.y, p.z],
    rotation: [q.x, q.y, q.z, q.w],
    scale: [s.x, s.y, s.z],
  };
}

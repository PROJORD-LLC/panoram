// Panoram's orb as the loader (orb.wasm is Panoram's own src/orb.rs, so it
// moves as the bar's does):
//   'loading'   the page itself is working: the bar's busy breath;
//   'internet'  waiting on the network: the orb searching the web, a small
//               orb circling it and passing behind on the far side.
//
// orbLoader({ size, kind, delay }) gives a canvas `size` px square, the orb
// 32/60 of it across (60 is the bar's own orb). With `delay` (ms) it eases in
// only after that long, so a short wait never flashes it. One animation loop
// draws every loader, only those on screen, and stops when none is. With
// Reduce Motion each loader is one still orb.

import { ORB_COLORS } from './colors.js';

const BOX = 60; // the bar's logical pixels across a loader
const KINDS = { loading: 0, internet: 1 };
const EASE = 'cubic-bezier(0.4, 0, 0.2, 1)';
const REST = 2000; // ms: the orb has settled by then
const reduceQuery = typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : null;

let ready = null;
/** Fetches and starts the orb once; later calls share it. */
export function preloadOrb() {
  ready ??= fetch(new URL('./orb.wasm', import.meta.url))
    .then((r) => (r.ok ? r.arrayBuffer() : Promise.reject(new Error(`orb.wasm: ${r.status}`))))
    .then((bytes) => WebAssembly.instantiate(bytes, {}))
    .then(({ instance }) => instance.exports)
    .catch((err) => { ready = null; throw err; });
  return ready;
}

const live = new Set();
const byCanvas = new WeakMap();
let raf = 0;
let seen = null;

function watch(it) {
  seen ??= new IntersectionObserver((entries) => {
    for (const e of entries) {
      const x = byCanvas.get(e.target);
      if (x) x.visible = e.isIntersecting;
    }
    kick();
  });
  byCanvas.set(it.canvas, it);
  seen.observe(it.canvas);
}

const moving = (it) => it.visible && it.shown && !it.still;

function kick() {
  if (!raf && [...live].some(moving)) raf = requestAnimationFrame(tick);
}

// Ends loaders taken off the page (once they had been on it).
function sweep() {
  for (const it of [...live]) {
    if (it.canvas.isConnected) it.placed = true;
    else if (it.placed) drop(it);
  }
}

function tick(now) {
  raf = 0;
  sweep();
  for (const it of live) if (moving(it)) draw(it, now);
  kick();
}

function drop(it) {
  live.delete(it);
  seen?.unobserve(it.canvas);
  it.wasm.orb_free(it.id);
}

function draw(it, now) {
  const { wasm, canvas } = it;
  const t = (now - it.t0) / 1000;
  const dt = it.last == null ? 0 : t - it.last;
  it.last = t;
  const w = canvas.width, h = canvas.height;
  const ptr = wasm.orb_draw(it.id, dt, t, it.reduce ? 1 : 0, w, h, w / BOX);
  if (!ptr) return;
  const px = new Uint8ClampedArray(wasm.memory.buffer, ptr, w * h * 4);
  it.ctx.putImageData(new ImageData(px, w, h), 0, 0);
}

/**
 * Changes what a loader shows, on the same orb: the small orb eases in or
 * out as it does on the bar.
 */
export function setOrbKind(canvas, kind) {
  canvas.orbKind = kind;
  const it = byCanvas.get(canvas);
  if (!it) return; // not started yet: it starts with this kind
  it.wasm.orb_kind(it.id, KINDS[kind] ?? 0, (performance.now() - it.t0) / 1000);
  if (it.still) draw(it, performance.now() + REST);
  kick();
}

/**
 * A loader: a canvas with Panoram's orb, 'loading' (the page is working) or
 * 'internet' (waiting on the network). Taking it off the page ends it.
 */
export function orbLoader({ size = BOX, kind = 'loading', delay = 0, label = 'Loading' } = {}) {
  const canvas = document.createElement('canvas');
  canvas.className = 'orb-loader';
  canvas.orbKind = kind;
  canvas.setAttribute('role', 'img');
  canvas.setAttribute('aria-label', label);
  const dpr = Math.min(3, Math.max(1, Math.round((globalThis.devicePixelRatio || 1) * 2) / 2));
  canvas.width = canvas.height = Math.round(size * dpr);
  const reduce = !!reduceQuery?.matches;
  const s = canvas.style;
  s.display = 'block';
  s.width = s.height = `${size}px`;
  s.flex = 'none';
  s.opacity = '0';
  if (!reduce) {
    s.transform = 'scale(0.6)';
    s.transition = `opacity 450ms ${EASE}, transform 450ms ${EASE}`;
  }
  let it = null;
  const show = () => {
    s.opacity = '1';
    s.transform = 'none';
    if (it) { it.shown = true; kick(); }
  };
  const start = performance.now();
  preloadOrb().then((wasm) => {
    const t0 = performance.now();
    const id = wasm.orb_new(0);
    const [[a, b, c], [d, e, f], [g, h, i]] = ORB_COLORS;
    wasm.orb_colors(id, a, b, c, d, e, f, g, h, i);
    wasm.orb_kind(id, KINDS[canvas.orbKind] ?? 0, 0);
    sweep();
    it = { canvas, ctx: canvas.getContext('2d'), wasm, id, t0, last: null, reduce, still: reduce, visible: false, shown: false, placed: false };
    live.add(it);
    watch(it);
    // Reduce Motion: one still orb, drawn as it rests.
    if (reduce) draw(it, t0 + REST);
    setTimeout(() => requestAnimationFrame(show), Math.max(0, delay - (performance.now() - start)));
  }).catch(() => {});
  return canvas;
}

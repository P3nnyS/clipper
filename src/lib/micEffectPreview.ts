import type { MicEffect } from "../types/app";

interface AttachedChain {
  ctx: AudioContext;
  source: MediaElementAudioSourceNode;
  activeNodes: AudioNode[];
  currentEffect: MicEffect;
}

const attachedMap = new WeakMap<HTMLMediaElement, AttachedChain>();

function makeBitcrushOverdriveCurve(levels = 16, drive = 4.2): Float32Array<ArrayBuffer> {
  const n = 2048;
  const buf = new ArrayBuffer(n * 4);
  const curve = new Float32Array(buf);
  for (let i = 0; i < n; i++) {
    const x = (i * 2) / n - 1;
    const driven = Math.tanh(x * drive);
    const quantized = Math.round(driven * levels) / levels;
    curve[i] = Math.max(-1, Math.min(1, quantized));
  }
  return curve;
}

function disconnectChainNodes(chain: AttachedChain): void {
  try {
    chain.source.disconnect();
  } catch {
    // Ignore already-disconnected errors.
  }
  for (const node of chain.activeNodes) {
    try {
      node.disconnect();
    } catch {
      // Ignore already-disconnected errors.
    }
  }
  chain.activeNodes = [];
}

/**
 * Applies a live Web Audio API preview for `2009 Headset` or `Dogshit Mic`.
 * Never attaches `MediaElementAudioSourceNode` while `effect === "off"` so untouched
 * clips experience zero Web Audio overhead or coloration. Once attached on an element,
 * returning to `"off"` bypasses straight `source -> destination`.
 */
export function applyLiveMicEffect(
  el: HTMLMediaElement | null,
  effect: MicEffect,
): void {
  if (!el) return;

  let chain = attachedMap.get(el);
  if (!chain) {
    if (effect === "off") return;
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return;
    try {
      const ctx = new AudioCtx();
      const source = ctx.createMediaElementSource(el);
      chain = { ctx, source, activeNodes: [], currentEffect: "off" };
      attachedMap.set(el, chain);
    } catch {
      return;
    }
  }

  if (chain.ctx.state === "suspended" && effect !== "off") {
    void chain.ctx.resume().catch(() => {});
  }

  if (chain.currentEffect === effect) return;
  disconnectChainNodes(chain);
  chain.currentEffect = effect;

  if (effect === "off") {
    chain.source.connect(chain.ctx.destination);
    return;
  }

  const { ctx, source } = chain;
  if (effect === "headset_2009") {
    const hp = ctx.createBiquadFilter();
    hp.type = "highpass";
    hp.frequency.value = 300;
    hp.Q.value = 0.8;

    const lp = ctx.createBiquadFilter();
    lp.type = "lowpass";
    lp.frequency.value = 3200;
    lp.Q.value = 0.8;

    const comp = ctx.createDynamicsCompressor();
    comp.threshold.value = -24;
    comp.knee.value = 12;
    comp.ratio.value = 6;
    comp.attack.value = 0.005;
    comp.release.value = 0.12;

    const makeup = ctx.createGain();
    makeup.gain.value = 1.65;

    const limiter = ctx.createDynamicsCompressor();
    limiter.threshold.value = -1.0;
    limiter.knee.value = 0;
    limiter.ratio.value = 20;
    limiter.attack.value = 0.001;
    limiter.release.value = 0.05;

    source.connect(hp);
    hp.connect(lp);
    lp.connect(comp);
    comp.connect(makeup);
    makeup.connect(limiter);
    limiter.connect(ctx.destination);
    chain.activeNodes = [hp, lp, comp, makeup, limiter];
    return;
  }

  // `dogshit_mic`: narrow band + stepped bitcrush/overdrive + safe hard limiter.
  const hp = ctx.createBiquadFilter();
  hp.type = "highpass";
  hp.frequency.value = 380;
  hp.Q.value = 1.1;

  const lp = ctx.createBiquadFilter();
  lp.type = "lowpass";
  lp.frequency.value = 2600;
  lp.Q.value = 1.1;

  const shaper = ctx.createWaveShaper();
  shaper.curve = makeBitcrushOverdriveCurve(14, 4.8);
  shaper.oversample = "none";

  const makeup = ctx.createGain();
  makeup.gain.value = 1.75;

  const limiter = ctx.createDynamicsCompressor();
  limiter.threshold.value = -1.3;
  limiter.knee.value = 0;
  limiter.ratio.value = 20;
  limiter.attack.value = 0.001;
  limiter.release.value = 0.04;

  source.connect(hp);
  hp.connect(lp);
  lp.connect(shaper);
  shaper.connect(makeup);
  makeup.connect(limiter);
  limiter.connect(ctx.destination);
  chain.activeNodes = [hp, lp, shaper, makeup, limiter];
}

import type { MicEffect } from "../types/app";

interface AttachedChain {
  source: MediaElementAudioSourceNode;
  dryGain: GainNode;
  hsWetGain: GainNode;
  dsWetGain: GainNode;
  masterGain: GainNode;
  nodes: AudioNode[];
  currentEffect: MicEffect;
}

let sharedCtx: AudioContext | null = null;
const attachedMap = new WeakMap<HTMLMediaElement, AttachedChain>();

function getSharedAudioContext(): AudioContext | null {
  const AudioCtx =
    window.AudioContext ||
    (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!AudioCtx) return null;
  if (!sharedCtx || sharedCtx.state === "closed") {
    sharedCtx = new AudioCtx();
  }
  return sharedCtx;
}

function makeBitcrushOverdriveCurve(levels = 14, drive = 4.8): Float32Array<ArrayBuffer> {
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

function buildChainForElement(ctx: AudioContext, el: HTMLMediaElement): AttachedChain {
  const source = ctx.createMediaElementSource(el);
  const masterGain = ctx.createGain();
  masterGain.gain.value = 1;
  masterGain.connect(ctx.destination);

  // Dry bypass branch
  const dryGain = ctx.createGain();
  dryGain.gain.value = 1;
  source.connect(dryGain);
  dryGain.connect(masterGain);

  // 2009 Headset branch (300–3200 Hz band + heavy compression + safe limiter)
  const hsHp = ctx.createBiquadFilter();
  hsHp.type = "highpass";
  hsHp.frequency.value = 300;
  hsHp.Q.value = 0.8;
  const hsLp = ctx.createBiquadFilter();
  hsLp.type = "lowpass";
  hsLp.frequency.value = 3200;
  hsLp.Q.value = 0.8;
  const hsComp = ctx.createDynamicsCompressor();
  hsComp.threshold.value = -24;
  hsComp.knee.value = 12;
  hsComp.ratio.value = 6;
  hsComp.attack.value = 0.005;
  hsComp.release.value = 0.12;
  const hsMakeup = ctx.createGain();
  hsMakeup.gain.value = 1.65;
  const hsLim = ctx.createDynamicsCompressor();
  hsLim.threshold.value = -1.0;
  hsLim.knee.value = 0;
  hsLim.ratio.value = 20;
  hsLim.attack.value = 0.001;
  hsLim.release.value = 0.05;
  const hsWetGain = ctx.createGain();
  hsWetGain.gain.value = 0;
  source.connect(hsHp);
  hsHp.connect(hsLp);
  hsLp.connect(hsComp);
  hsComp.connect(hsMakeup);
  hsMakeup.connect(hsLim);
  hsLim.connect(hsWetGain);
  hsWetGain.connect(masterGain);

  // Dogshit Mic branch (380–2600 Hz band + stepped overdrive/bitcrush + safe limiter)
  const dsHp = ctx.createBiquadFilter();
  dsHp.type = "highpass";
  dsHp.frequency.value = 380;
  dsHp.Q.value = 1.1;
  const dsLp = ctx.createBiquadFilter();
  dsLp.type = "lowpass";
  dsLp.frequency.value = 2600;
  dsLp.Q.value = 1.1;
  const dsShaper = ctx.createWaveShaper();
  dsShaper.curve = makeBitcrushOverdriveCurve(14, 4.8);
  dsShaper.oversample = "none";
  const dsMakeup = ctx.createGain();
  dsMakeup.gain.value = 1.75;
  const dsLim = ctx.createDynamicsCompressor();
  dsLim.threshold.value = -1.3;
  dsLim.knee.value = 0;
  dsLim.ratio.value = 20;
  dsLim.attack.value = 0.001;
  dsLim.release.value = 0.04;
  const dsWetGain = ctx.createGain();
  dsWetGain.gain.value = 0;
  source.connect(dsHp);
  dsHp.connect(dsLp);
  dsLp.connect(dsShaper);
  dsShaper.connect(dsMakeup);
  dsMakeup.connect(dsLim);
  dsLim.connect(dsWetGain);
  dsWetGain.connect(masterGain);

  return {
    source,
    dryGain,
    hsWetGain,
    dsWetGain,
    masterGain,
    nodes: [
      source,
      masterGain,
      dryGain,
      hsHp,
      hsLp,
      hsComp,
      hsMakeup,
      hsLim,
      hsWetGain,
      dsHp,
      dsLp,
      dsShaper,
      dsMakeup,
      dsLim,
      dsWetGain,
    ],
    currentEffect: "off",
  };
}

/**
 * Resumes the shared `AudioContext` if Chromium/WebView2 auto-suspended it.
 */
export function resumeMicEffectAudio(): void {
  if (sharedCtx && sharedCtx.state === "suspended") {
    void sharedCtx.resume().catch(() => {});
  }
}

/**
 * Routes a same-origin `blob:` `<audio>` element through a persistent dry/wet Web Audio graph.
 * Refuses non-`blob:` sources (like `asset://`) so WebView2 CORS rules can never output silence.
 * Volume/mute gain is applied smoothly on `masterGain` (`gain = 0` when muted or volume = 0).
 */
export function applyLiveMicEffect(
  el: HTMLMediaElement | null,
  effect: MicEffect,
  linearGain: number,
  isMuted: boolean,
): void {
  if (!el) return;
  const src = el.currentSrc || el.src || "";
  if (!src.startsWith("blob:")) {
    return;
  }

  let chain = attachedMap.get(el);
  if (!chain) {
    if (effect === "off") {
      return;
    }
    const ctx = getSharedAudioContext();
    if (!ctx) return;
    try {
      chain = buildChainForElement(ctx, el);
      attachedMap.set(el, chain);
      // Keep element unmuted at unity gain so masterGain controls 0%–200% & mute without double scaling.
      el.muted = false;
      el.volume = 1;
    } catch {
      return;
    }
  }

  const ctx = sharedCtx;
  if (!ctx) return;
  if (ctx.state === "suspended") {
    void ctx.resume().catch(() => {});
  }

  el.muted = false;
  el.volume = 1;

  const now = ctx.currentTime;
  const safeGain = isMuted ? 0 : Math.max(0, Math.min(2, linearGain));
  chain.masterGain.gain.setTargetAtTime(safeGain, now, 0.01);
  chain.dryGain.gain.setTargetAtTime(effect === "off" ? 1 : 0, now, 0.008);
  chain.hsWetGain.gain.setTargetAtTime(effect === "headset_2009" ? 1 : 0, now, 0.008);
  chain.dsWetGain.gain.setTargetAtTime(effect === "dogshit_mic" ? 1 : 0, now, 0.008);
  chain.currentEffect = effect;
}

export function isMicEffectAttached(el: HTMLMediaElement | null): boolean {
  return Boolean(el && attachedMap.has(el));
}

export function releaseLiveMicEffect(el: HTMLMediaElement | null): void {
  if (!el) return;
  const chain = attachedMap.get(el);
  if (!chain) return;
  for (const n of chain.nodes) {
    try {
      n.disconnect();
    } catch {
      // Ignore already disconnected nodes.
    }
  }
  attachedMap.delete(el);
}

import { useEffect, useRef } from "preact/hooks";
import type { OrbState } from "../types";

const PALETTE: Record<OrbState, [string, string, string]> = {
  idle: ["#5eead4", "#38bdf8", "#6366f1"],
  listening: ["#a7f3d0", "#34d399", "#0ea5e9"],
  thinking: ["#c4b5fd", "#818cf8", "#38bdf8"],
  speaking: ["#fde68a", "#fbbf24", "#f472b6"],
};

export function Orb({ state, size = 44 }: { state: OrbState; size?: number }) {
  const ref = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = size * dpr;
    canvas.height = size * dpr;
    ctx.scale(dpr, dpr);

    let raf = 0;
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const start = performance.now();
    const [c1, c2, c3] = PALETTE[state];

    const draw = (now: number) => {
      const t = reduced ? 0 : (now - start) / 1000;
      const pulse = state === "idle" ? 1 + Math.sin(t * 1.6) * 0.035 : 1 + Math.sin(t * 3.2) * 0.02;
      const r = (size / 2 - 3) * pulse;
      ctx.clearRect(0, 0, size, size);

      const glow = ctx.createRadialGradient(size / 2, size / 2, r * 0.2, size / 2, size / 2, r * 1.55);
      glow.addColorStop(0, hexA(c2, 0.34));
      glow.addColorStop(1, hexA(c2, 0));
      ctx.fillStyle = glow;
      ctx.beginPath();
      ctx.arc(size / 2, size / 2, r * 1.55, 0, Math.PI * 2);
      ctx.fill();

      const g = ctx.createLinearGradient(0, 0, size, size);
      g.addColorStop(0, c1);
      g.addColorStop(0.55, c2);
      g.addColorStop(1, c3);
      ctx.fillStyle = g;
      ctx.beginPath();
      ctx.arc(size / 2, size / 2, r, 0, Math.PI * 2);
      ctx.fill();

      if (state === "thinking") {
        ctx.strokeStyle = hexA("#ffffff", 0.55);
        ctx.lineWidth = 1.4;
        const a0 = t * 2.2;
        const ring = r * 0.62;
        const step = (Math.PI * 2) / 3;
        for (let i = 0; i < 3; i += 1) {
          ctx.beginPath();
          ctx.arc(size / 2, size / 2, ring, a0 + i * step, a0 + i * step + 1.1);
          ctx.stroke();
        }
      } else if (state === "listening") {
        ctx.strokeStyle = hexA("#ffffff", 0.6);
        ctx.lineWidth = 1.4;
        const rr = r * (1 + (t * 0.8) % 0.7);
        ctx.globalAlpha = Math.max(0, 1 - ((t * 0.8) % 0.7));
        ctx.beginPath();
        ctx.arc(size / 2, size / 2, rr, 0, Math.PI * 2);
        ctx.stroke();
        ctx.globalAlpha = 1;
      } else if (state === "speaking") {
        ctx.fillStyle = hexA("#ffffff", 0.75);
        for (let i = 0; i < 5; i += 1) {
          const amp = 2 + Math.abs(Math.sin(t * 7 + i * 1.2)) * 6;
          ctx.fillRect(size / 2 - 9 + i * 4.2, size / 2 - amp / 2, 2, amp);
        }
      }

      raf = requestAnimationFrame(draw);
    };

    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  }, [state, size]);

  return <canvas ref={ref} class="orb" style={{ width: `${size}px`, height: `${size}px` }} aria-hidden="true" />;
}

function hexA(hex: string, alpha: number): string {
  const n = parseInt(hex.slice(1), 16);
  const r = (n >> 16) & 255;
  const g = (n >> 8) & 255;
  const b = n & 255;
  return `rgba(${r},${g},${b},${alpha})`;
}

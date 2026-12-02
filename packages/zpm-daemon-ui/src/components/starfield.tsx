import {useEffect, useRef} from 'react';

import {useTheme}          from '../lib/theme';

interface Star {
  x: number;
  y: number;
  r: number;
  alpha: number;
  phase: number;
  speed: number;
}

/**
 * A quiet take on the sky of the website: stars that twinkle in place (no
 * rotation, no shooting stars, nothing that would draw the eye away from the
 * output of the tasks), drawn at a low frame rate, and not at all when the
 * tab is hidden or when people prefer reduced motion.
 */
export function Starfield() {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const theme = useTheme();

  useEffect(() => {
    const canvas = canvasRef.current;
    const ctx = canvas?.getContext(`2d`);
    if (!canvas || !ctx)
      return undefined;

    const reducedMotion = window.matchMedia?.(`(prefers-reduced-motion: reduce)`).matches ?? false;
    const color = theme === `dark` ? `255, 255, 255` : `255, 190, 90`;
    const intensity = theme === `dark` ? 0.75 : 0.45;

    let stars: Array<Star> = [];
    let width = 0;
    let height = 0;

    const resize = () => {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      width = window.innerWidth;
      height = window.innerHeight;

      canvas.width = width * dpr;
      canvas.height = height * dpr;
      canvas.style.width = `${width}px`;
      canvas.style.height = `${height}px`;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      const count = Math.round(220 * (width * height) / (1920 * 1080));
      stars = Array.from({length: count}, () => ({
        x: Math.random() * width,
        y: Math.random() * height,
        r: Math.random() * 1.1 + 0.25,
        alpha: Math.random() * 0.6 + 0.3,
        phase: Math.random() * Math.PI * 2,
        speed: Math.random() * 0.8 + 0.3,
      }));
    };

    const draw = (t: number) => {
      ctx.clearRect(0, 0, width, height);
      for (const star of stars) {
        const twinkle = reducedMotion ? 0.8 : 0.6 + 0.4 * Math.sin(t * star.speed + star.phase);
        const a = star.alpha * twinkle * intensity;

        ctx.beginPath();
        ctx.arc(star.x, star.y, star.r, 0, Math.PI * 2);
        ctx.fillStyle = `rgba(${color}, ${a.toFixed(3)})`;
        ctx.fill();

        if (star.r > 1) {
          ctx.beginPath();
          ctx.arc(star.x, star.y, star.r * 3, 0, Math.PI * 2);
          ctx.fillStyle = `rgba(${color}, ${(a * 0.12).toFixed(3)})`;
          ctx.fill();
        }
      }
    };

    resize();
    draw(0);

    let frame = 0;
    let last = 0;
    const tick = (ts: number) => {
      frame = requestAnimationFrame(tick);
      if (document.hidden || ts - last < 1000 / 12)
        return;

      last = ts;
      draw(ts / 1000);
    };

    if (!reducedMotion)
      frame = requestAnimationFrame(tick);

    const onResize = () => {
      resize();
      draw(last / 1000);
    };

    window.addEventListener(`resize`, onResize);

    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener(`resize`, onResize);
    };
  }, [theme]);

  return <canvas ref={canvasRef} aria-hidden={true} className={`pointer-events-none fixed inset-0 z-[1]`} />;
}

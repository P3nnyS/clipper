import { cn } from "../../lib/utils";

interface ClipperLogoProps {
  className?: string;
}

export function ClipperLogo({ className }: ClipperLogoProps) {
  return (
    <svg
      viewBox="0 0 64 64"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      className={cn("h-7 w-7 shrink-0", className)}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id="clipper-bg" x1="8" y1="6" x2="56" y2="58" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#1c2029" />
          <stop offset="100%" stopColor="#0f1217" />
        </linearGradient>
        <linearGradient id="clipper-gold" x1="14" y1="14" x2="50" y2="50" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#ffca57" />
          <stop offset="100%" stopColor="#f59e0b" />
        </linearGradient>
      </defs>
      <rect
        x="2.5"
        y="2.5"
        width="59"
        height="59"
        rx="16"
        fill="url(#clipper-bg)"
        stroke="url(#clipper-gold)"
        strokeOpacity="0.4"
        strokeWidth="1.75"
      />
      {/* Viewfinder corners */}
      <path
        d="M15 24V17.5C15 16.1193 16.1193 15 17.5 15H24M40 15H46.5C47.8807 15 49 16.1193 49 17.5V24M49 40V46.5C49 47.8807 47.8807 49 46.5 49H40M24 49H17.5C16.1193 49 15 47.8807 15 46.5V40"
        stroke="url(#clipper-gold)"
        strokeWidth="3.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      {/* Play mark with subtle clip slash */}
      <path
        d="M27 23.2C27 21.85 28.48 21.02 29.63 21.72L41.15 28.72C42.26 29.4 42.26 31.01 41.15 31.69L29.63 38.69C28.48 39.39 27 38.56 27 37.21V23.2Z"
        fill="#fff7e8"
      />
      <path
        d="M31 37.8L38.2 26.2"
        stroke="#13161d"
        strokeOpacity="0.48"
        strokeWidth="2"
        strokeLinecap="round"
      />
    </svg>
  );
}

import { useId } from "react";

export function PrismLogo({ className = "h-6 w-6" }: { className?: string }) {
  const uid = useId().replace(/:/g, "");
  const leftId = `prism-l-${uid}`;
  const rightId = `prism-r-${uid}`;

  return (
    <svg
      viewBox="0 0 64 64"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      className={className}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={leftId} x1="32" y1="6" x2="10" y2="56" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#818CF8" />
          <stop offset="100%" stopColor="#4338CA" />
        </linearGradient>
        <linearGradient id={rightId} x1="32" y1="6" x2="54" y2="56" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#38BDF8" />
          <stop offset="100%" stopColor="#6366F1" />
        </linearGradient>
      </defs>
      <path d="M32 7L8.2 51.5C7.1 53.5 8.5 56 10.8 56H32V7Z" fill={`url(#${leftId})`} />
      <path d="M32 7L55.8 51.5C56.9 53.5 55.5 56 53.2 56H32V7Z" fill={`url(#${rightId})`} />
      <path d="M32 7V56" stroke="#FFFFFF" strokeOpacity="0.25" strokeWidth="1.2" />
      <path
        d="M27 29.8C27 28.4 28.5 27.6 29.7 28.3L41.2 35C42.4 35.7 42.4 37.3 41.2 38L29.7 44.7C28.5 45.4 27 44.6 27 43.2V29.8Z"
        fill="#FFFFFF"
        fillOpacity="0.95"
      />
    </svg>
  );
}

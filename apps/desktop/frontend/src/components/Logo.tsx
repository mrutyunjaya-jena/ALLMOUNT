interface LogoProps {
  size?: number;
  className?: string;
}

export function Logo({ size = 28, className = "" }: LogoProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 64 64"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      className={className}
      aria-label="ALLMOUNT Logo"
    >
      <rect
        x="2"
        y="2"
        width="60"
        height="60"
        rx="14"
        style={{
          fill: "var(--text-primary)",
          stroke: "var(--border-subtle)",
        }}
        strokeWidth="2"
      />
      <path
        d="M23.5 33.5H18.5C14.1 33.5 10.5 30 10.5 25.7C10.5 21.8 13.4 18.5 17.3 18C19.1 13 24.9 9.5 32 9.5C39.1 9.5 44.9 13 46.7 18C50.6 18.5 53.5 21.8 53.5 25.7C53.5 30 49.9 33.5 45.5 33.5H40.5"
        style={{ stroke: "var(--bg-main)" }}
        strokeWidth="3.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path
        d="M30.9 20.5Q32 19.3 33.1 20.5L39.8 27.3Q40.7 28.2 39.4 28.2H35.3V36.2Q35.3 38.8 37.8 40.2H26.2Q28.7 38.8 28.7 36.2V28.2H24.6Q23.3 28.2 24.2 27.3Z"
        style={{ fill: "var(--bg-main)" }}
      />
      <path
        d="M25.5 37.5H21.5Q19.2 37.5 17.8 39.3L13.7 46.2M38.5 37.5H42.5Q44.8 37.5 46.2 39.3L50.3 46.2"
        style={{ stroke: "var(--bg-main)" }}
        strokeWidth="3.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <rect
        x="13.5"
        y="43.8"
        width="37"
        height="9.4"
        rx="3.4"
        style={{ fill: "var(--text-primary)", stroke: "var(--bg-main)" }}
        strokeWidth="3.5"
        strokeLinejoin="round"
      />
      <circle cx="43.8" cy="48.5" r="2.0" style={{ fill: "var(--bg-main)" }} />
    </svg>
  );
}

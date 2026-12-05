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
        d="M32 13L49 43H40.5L32 27.5L23.5 43H15L32 13Z"
        style={{ fill: "var(--bg-main)" }}
      />
      <rect
        x="24.5"
        y="34.5"
        width="15"
        height="4.5"
        rx="1"
        style={{ fill: "var(--bg-main)" }}
      />
      <rect
        x="15"
        y="46.5"
        width="34"
        height="4.5"
        rx="1.5"
        style={{ fill: "var(--bg-main)" }}
      />
    </svg>
  );
}

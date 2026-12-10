// The Deiden mark: a D drawn as fingerprint ridges. Source and every icon made
// from it: assets/brand, scripts/brand/generate_icons.py.
const RIDGES = [
  "M20 68V14H44A36 36 0 0 1 44 86H36",
  "M33 58V27H44A23 23 0 0 1 44 73H33",
  "M46 40A10 10 0 0 1 46 60",
];
// Two ridges for small sizes (about 24 px and below), where three blur.
const RIDGES_COMPACT = [
  "M20 66V14H44A36 36 0 0 1 44 86H36",
  "M40 36A14 14 0 0 1 40 64",
];

export const Logo = ({
  compact = false,
  ...props
}: React.SVGProps<SVGSVGElement> & { compact?: boolean }) => (
  <svg
    xmlns="http://www.w3.org/2000/svg"
    width={1200}
    height={1200}
    role="graphics-symbol img"
    fill="none"
    stroke="currentColor"
    strokeWidth={compact ? 11 : 8}
    strokeLinecap="round"
    strokeLinejoin="round"
    viewBox="0 0 100 100"
    {...props}
  >
    <title>Deiden Browser</title>
    {(compact ? RIDGES_COMPACT : RIDGES).map((d) => (
      <path key={d} d={d} />
    ))}
  </svg>
);

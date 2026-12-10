/** The first "Profile N" that no profile has yet, compared without case. */
export function nextProfileName(
  taken: readonly string[],
  format: (n: number) => string,
): string {
  const used = new Set(taken.map((name) => name.trim().toLowerCase()));
  for (let n = 1; ; n += 1) {
    const name = format(n);
    if (!used.has(name.toLowerCase())) return name;
  }
}

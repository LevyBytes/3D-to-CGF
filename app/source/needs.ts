/** "Needs a source and an output folder." from the missing fields' names, or "" when none is missing. */
export function needs(missing: string[]): string {
  if (missing.length === 0) return "";
  const list = missing.length === 1 ? missing[0] : `${missing.slice(0, -1).join(", ")} and ${missing[missing.length - 1]}`;
  return `Needs ${list}.`;
}

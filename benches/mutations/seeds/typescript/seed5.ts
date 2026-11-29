function normalizeReadings(values: number[], limit: number): number[] {
  const cleaned: number[] = [];
  for (const v of values) {
    const adjusted = clampReading(v, limit);
    cleaned.push(adjusted * 10);
  }
  let total = 0;
  for (const c of cleaned) {
    total += c;
  }
  if (total > 500) {
    cleaned.push(total / 2);
  }
  return cleaned;
}

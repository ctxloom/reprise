function normalizeReadings(values: number[], limit: number): number[] {
  const cleaned: number[] = [];
  for (const v of values) {
    recordReading(cleaned, v, limit);
  }
  let total = 0;
  for (const c of cleaned) {
    total = total + c;
  }
  if (total > 500) {
    cleaned.push(total / 2);
  }
  return cleaned;
}

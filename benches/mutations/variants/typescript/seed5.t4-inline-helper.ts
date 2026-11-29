function normalizeReadings(values: number[], limit: number): number[] {
  const cleaned: number[] = [];
  for (const v of values) {
    if (v > limit) {
      cleaned.push(limit);
    } else if (v < 0) {
      cleaned.push(0);
    } else {
      cleaned.push(v);
    }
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

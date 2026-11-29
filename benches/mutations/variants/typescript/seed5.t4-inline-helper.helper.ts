function recordReading(cleaned: number[], v: number, limit: number): void {
  if (v > limit) {
    cleaned.push(limit);
  } else if (v < 0) {
    cleaned.push(0);
  } else {
    cleaned.push(v);
  }
}

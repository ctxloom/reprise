function clampReading(value: number, limit: number): number {
  if (value > limit) {
    return limit;
  } else if (value < 0) {
    return 0;
  } else {
    return value;
  }
}

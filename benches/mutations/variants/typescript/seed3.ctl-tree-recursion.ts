function reducePair(a: number, b: number, log: string[]): number {
  if (b === 0) {
    return a;
  }
  log.push("step: " + a + " " + b);
  const left = reducePair(b, a % b, log);
  const right = reducePair(b % 3, a, log);
  return Math.max(left, right);
}

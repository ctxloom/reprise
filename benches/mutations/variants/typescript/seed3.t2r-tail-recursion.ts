function reducePair(a: number, b: number, log: string[]): number {
  if (b === 0) {
    return a;
  }
  log.push("step: " + a + " " + b);
  return reducePair(b, a % b, log);
}

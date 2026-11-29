function reducePair(a: number, b: number, log: string[]): number {
  while (b !== 0) {
    log.push("step: " + a + " " + b);
    [a, b] = [b, a % b];
  }
  return a;
}

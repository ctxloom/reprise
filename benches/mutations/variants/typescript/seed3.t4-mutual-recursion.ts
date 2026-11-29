function reducePair(a: number, b: number, log: string[]): number {
  if (b === 0) {
    return a;
  }
  return shrinkPair(a, b, log);
}

function shrinkPair(a: number, b: number, log: string[]): number {
  log.push("step: " + a + " " + b);
  return reducePair(b, a % b, log);
}

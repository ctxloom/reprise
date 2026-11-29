fun countHalvings(n: Long, steps: Long, log: MutableList<String>): Long {
    if (n <= 1L) {
        return steps
    }
    log.add("step: " + n + " " + steps)
    return countHalvings(n / 2, steps + 1, log)
}

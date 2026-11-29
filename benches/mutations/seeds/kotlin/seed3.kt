fun countHalvings(n: Long, steps: Long, log: MutableList<String>): Long {
    while (n > 1L) {
        log.add("step: " + n + " " + steps)
        n = n / 2
        steps = steps + 1
    }
    return steps
}

fun countHalvings(n: Long, steps: Long, log: MutableList<String>): Long {
    if (n <= 1L) {
        return steps
    }
    log.add("step: " + n + " " + steps)
    val left = countHalvings(n / 2, steps + 1, log)
    val right = countHalvings(n / 3, steps + 1, log)
    return maxOf(left, right)
}

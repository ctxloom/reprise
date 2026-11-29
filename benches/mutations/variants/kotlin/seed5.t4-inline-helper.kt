fun normalizeReadings(values: List<Double>, limit: Double): List<Double> {
    val cleaned = mutableListOf<Double>()
    for (v in values) {
        val adjusted = if (v > limit) {
            limit
        } else if (v < 0.0) {
            0.0
        } else {
            v
        }
        cleaned.add(adjusted * 10.0)
    }
    var total = 0.0
    for (c in cleaned) {
        total += c
    }
    if (total > 500.0) {
        cleaned.add(total / 2.0)
    }
    return cleaned
}
